//! Only signed public test vectors reach observe_signed_floor. Payload bytes in
//! these fixtures are deliberately not asserted to be valid account snapshots.
//! Vectors independently generated with hashlib, PyNaCl and BLAKE3.
use super::*;
use crate::account_backup_test_vectors::{BASE, CONFLICT, MAX, NEXT, TIE, hex_blob, owner};
use hub_crypto::{AccountMnemonic, account_backup::verify_account_backup};
use std::sync::Arc;

fn device(byte: u8) -> DeviceId {
    DeviceId::from_bytes([byte; 32])
}
fn observe(
    store: &Store,
    fixture: &str,
) -> Result<OwnAccountBackupObserveOutcome, OwnAccountBackupVersionError> {
    let bytes = hex_blob(fixture);
    let verified = verify_account_backup(&bytes, owner()).unwrap();
    store
        .own_account_backup_versions()
        .observe_signed_floor(owner(), &verified)
}

#[test]
fn abandoned_committed_reservations_are_burnt_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    assert_eq!(
        store
            .own_account_backup_versions()
            .reserve(owner(), device(1))
            .unwrap()
            .counter,
        1
    );
    // No encryption/export follows this reservation: it remains burnt.
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    let next = store
        .own_account_backup_versions()
        .reserve(owner(), device(2))
        .unwrap();
    assert_eq!(
        next,
        AccountBackupVersion {
            counter: 2,
            author_device_id: device(2)
        }
    );
    assert!(
        store
            .own_account_backup_versions()
            .state(owner())
            .unwrap()
            .signed_floor
            .is_none()
    );
}

#[test]
fn unfinished_local_reservation_does_not_hide_a_newer_signed_sibling_backup() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    observe(&store, BASE).unwrap();
    assert_eq!(
        store
            .own_account_backup_versions()
            .reserve(owner(), device(1))
            .unwrap()
            .counter,
        10
    );
    assert_eq!(
        store
            .own_account_backup_versions()
            .reserve(owner(), device(1))
            .unwrap()
            .counter,
        11
    );
    assert!(matches!(
        observe(&store, NEXT),
        Ok(OwnAccountBackupObserveOutcome::Advanced)
    ));
    let state = store.own_account_backup_versions().state(owner()).unwrap();
    assert_eq!(state.reserved_counter, 11);
    assert_eq!(state.signed_floor.unwrap().version.counter, 10);
    assert_eq!(
        store
            .own_account_backup_versions()
            .reserve(owner(), device(1))
            .unwrap()
            .counter,
        12
    );
}

#[test]
fn signed_floor_survives_restart_and_orders_ties_without_silent_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    assert!(matches!(
        observe(&store, BASE),
        Ok(OwnAccountBackupObserveOutcome::Advanced)
    ));
    let before = store.own_account_backup_versions().state(owner()).unwrap();
    assert!(matches!(
        observe(&store, CONFLICT),
        Err(OwnAccountBackupVersionError::Conflict)
    ));
    assert_eq!(
        store.own_account_backup_versions().state(owner()).unwrap(),
        before
    );
    assert!(matches!(
        observe(&store, BASE),
        Ok(OwnAccountBackupObserveOutcome::AlreadyKnown)
    ));
    assert!(matches!(
        observe(&store, TIE),
        Ok(OwnAccountBackupObserveOutcome::Advanced)
    ));
    assert!(matches!(
        observe(&store, BASE),
        Err(OwnAccountBackupVersionError::Rollback)
    ));
    let floor = store.own_account_backup_versions().state(owner()).unwrap();
    drop(store);
    let reopened = Store::open(Some(dir.path())).unwrap();
    assert_eq!(
        reopened
            .own_account_backup_versions()
            .state(owner())
            .unwrap(),
        floor
    );
    assert!(matches!(
        observe(&reopened, BASE),
        Err(OwnAccountBackupVersionError::Rollback)
    ));
    assert_eq!(
        reopened
            .own_account_backup_versions()
            .reserve(owner(), device(1))
            .unwrap()
            .counter,
        10
    );
}

#[test]
fn wrong_owner_and_invalid_bytes_cannot_advance_a_floor() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let bytes = hex_blob(BASE);
    let verified = verify_account_backup(&bytes, owner()).unwrap();
    let other = AccountId::from_bytes([9; 32]);
    assert!(matches!(
        store
            .own_account_backup_versions()
            .observe_signed_floor(other, &verified),
        Err(OwnAccountBackupVersionError::OwnerMismatch),
    ));
    assert_eq!(
        store.own_account_backup_versions().state(other).unwrap(),
        OwnAccountBackupVersionState::default()
    );
    let mut tampered = bytes;
    *tampered.last_mut().unwrap() ^= 1;
    assert!(verify_account_backup(&tampered, owner()).is_err());
    assert_eq!(
        store.own_account_backup_versions().state(owner()).unwrap(),
        OwnAccountBackupVersionState::default()
    );
}

#[test]
fn concurrent_reservations_are_unique_and_committed_before_return() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Some(dir.path())).unwrap());
    let tasks: Vec<_> = (1..=8)
        .map(|byte| {
            let store = Arc::clone(&store);
            std::thread::spawn(move || {
                store
                    .own_account_backup_versions()
                    .reserve(owner(), device(byte))
                    .unwrap()
            })
        })
        .collect();
    let mut counters: Vec<_> = tasks
        .into_iter()
        .map(|task| task.join().unwrap().counter)
        .collect();
    counters.sort_unstable();
    assert_eq!(counters, (1..=8).collect::<Vec<_>>());
    assert_eq!(
        store
            .own_account_backup_versions()
            .state(owner())
            .unwrap()
            .reserved_counter,
        8
    );
}

/// HUNT-recovery-1 exit: a fresh start reserves at least its floor (the wall clock), and the
/// chain continues above it; a lower floor never lowers the next counter.
#[test]
fn a_reservation_floor_only_raises_the_counter() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let write = crate::durable_write(&store.database()).unwrap();
    assert_eq!(
        reserve_in_write(&write, owner(), device(1), 0)
            .unwrap()
            .counter,
        1
    );
    assert_eq!(
        reserve_in_write(&write, owner(), device(1), 1_000)
            .unwrap()
            .counter,
        1_000
    );
    assert_eq!(
        reserve_in_write(&write, owner(), device(1), 5)
            .unwrap()
            .counter,
        1_001
    );
}

#[test]
fn an_aborted_transaction_publishes_neither_reservation_nor_row() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    {
        let write = crate::durable_write(&store.database()).unwrap();
        reserve_in_write(&write, owner(), device(1), 0).unwrap();
        // Drop without commit simulates cancellation before publication.
    }
    assert_eq!(
        store.own_account_backup_versions().state(owner()).unwrap(),
        OwnAccountBackupVersionState::default()
    );
    assert_eq!(
        store
            .own_account_backup_versions()
            .reserve(owner(), device(1))
            .unwrap()
            .counter,
        1
    );
}

#[test]
fn exhaustion_refuses_without_changing_the_last_signed_floor() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    observe(&store, MAX).unwrap();
    let before = store.own_account_backup_versions().state(owner()).unwrap();
    assert!(matches!(
        store
            .own_account_backup_versions()
            .reserve(owner(), device(1)),
        Err(OwnAccountBackupVersionError::Exhausted),
    ));
    assert_eq!(
        store.own_account_backup_versions().state(owner()).unwrap(),
        before
    );
}

#[test]
fn malformed_durable_row_is_never_reset_to_zero() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let mut bytes = encode_state(OwnAccountBackupVersionState {
        reserved_counter: 9,
        signed_floor: Some(OwnAccountBackupSignedFloor {
            version: AccountBackupVersion {
                counter: 10,
                author_device_id: device(33),
            },
            ciphertext_hash: [1; 32],
        }),
        adopted_floor: None,
    });
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)
        .unwrap()
        .insert(owner().as_bytes().as_slice(), bytes.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        store
            .own_account_backup_versions()
            .reserve(owner(), device(1)),
        Err(OwnAccountBackupVersionError::Corrupt),
    ));
    bytes.push(0);
    assert!(decode_state(&bytes).is_err());
    assert!(decode_state(&[0; 11]).is_err());
}

#[test]
fn stale_snapshot_never_advances_floor_or_calls_file_promoter() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let bytes = hex_blob(BASE);
    let verified = verify_account_backup(&bytes, owner()).unwrap();
    let binding = export_binding(&store);
    let write = store.database().begin_write().unwrap();
    crate::account_evidence::touch_account_in_write(&write, owner()).unwrap();
    write.commit().unwrap();
    let before = store.own_account_backup_versions().state(owner()).unwrap();
    assert!(matches!(
        store
            .own_account_backup_versions()
            .observe_export_signed_floor(&binding, &verified),
        Err(OwnAccountBackupVersionError::StaleSnapshot)
    ));
    assert_eq!(
        store.own_account_backup_versions().state(owner()).unwrap(),
        before
    );
    let called = std::cell::Cell::new(false);
    assert!(matches!(
        store
            .own_account_backup_versions()
            .promote_current_export(&binding, &verified, || {
                called.set(true);
                Ok(())
            }),
        Err(OwnAccountBackupVersionError::StaleSnapshot)
    ));
    assert!(!called.get());
}

#[test]
fn file_promotion_requires_exact_current_signed_copy_and_preserves_floor_on_io_failure() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let base_bytes = hex_blob(BASE);
    let base = verify_account_backup(&base_bytes, owner()).unwrap();
    let binding = export_binding(&store);
    store
        .own_account_backup_versions()
        .observe_export_signed_floor(&binding, &base)
        .unwrap();
    let before = store.own_account_backup_versions().state(owner()).unwrap();
    assert!(matches!(
        store.own_account_backup_versions().promote_current_export(
            &binding,
            &base,
            || Err::<(), _>(std::io::Error::other("staging failure"))
        ),
        Err(OwnAccountBackupVersionError::Promotion(_))
    ));
    assert_eq!(
        store.own_account_backup_versions().state(owner()).unwrap(),
        before
    );
    observe(&store, NEXT).unwrap();
    let called = std::cell::Cell::new(false);
    assert!(matches!(
        store
            .own_account_backup_versions()
            .promote_current_export(&binding, &base, || {
                called.set(true);
                Ok(())
            }),
        Err(OwnAccountBackupVersionError::StaleSnapshot)
    ));
    assert!(!called.get());
}

fn export_binding(store: &Store) -> OwnAccountBackupExportBinding {
    export_binding_seed(store, 30)
}
fn export_binding_seed(store: &Store, seed: u8) -> OwnAccountBackupExportBinding {
    struct Pattern(u8);
    impl hub_crypto::EntropySource for Pattern {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), hub_crypto::EntropyError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }
    let mnemonic = AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap();
    let root = mnemonic.derive_root_signing_key().unwrap();
    let mut entropy = Pattern(seed);
    let device = hub_crypto::DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let endpoint = hub_crypto::IrohEndpointSecret::from_bytes([31; 32]);
    let authorization = root
        .authorize_device(
            &device,
            endpoint.endpoint_id(),
            hub_core::governance::GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let password = hub_crypto::VaultPassword::new("export-binding-fixture");
    let root_vault =
        hub_crypto::VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
    let device_vault = hub_crypto::VaultRecord::seal_device_password(
        owner(),
        &device,
        &endpoint,
        &password,
        &mut entropy,
    )
    .unwrap();
    store
        .install_initial_identity(
            &crate::InitialIdentity::new(root_vault, device_vault, authorization).unwrap(),
        )
        .unwrap();
    store
        .own_account_backup_versions()
        .prepare_export_binding(store.local_identity().unwrap().unwrap())
        .unwrap()
}

#[test]
fn exact_installed_identity_guard_prevents_reservation_floor_and_file_change() {
    let dir = tempfile::tempdir().unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let other = Store::open(Some(other_dir.path())).unwrap();
    let binding = export_binding(&store);
    let _other_binding = export_binding_seed(&other, 40);
    let bytes = hex_blob(BASE);
    let verified = verify_account_backup(&bytes, owner()).unwrap();
    store
        .own_account_backup_versions()
        .observe_export_signed_floor(&binding, &verified)
        .unwrap();
    let before = store.own_account_backup_versions().state(owner()).unwrap();
    // An actual different installed device marker, with a valid encoding, changes
    // identity without touching this database evidence revision.
    std::fs::copy(
        other_dir.path().join("identity.current"),
        dir.path().join("identity.current"),
    )
    .unwrap();
    assert!(
        store
            .own_account_backup_versions()
            .reserve_export(&binding, 0)
            .is_err()
    );
    assert!(
        store
            .own_account_backup_versions()
            .observe_export_signed_floor(&binding, &verified)
            .is_err()
    );
    let called = std::cell::Cell::new(false);
    assert!(
        store
            .own_account_backup_versions()
            .promote_current_export(&binding, &verified, || {
                called.set(true);
                Ok(())
            })
            .is_err()
    );
    assert!(!called.get());
    assert_eq!(
        store.own_account_backup_versions().state(owner()).unwrap(),
        before
    );
}

#[test]
fn changed_authority_frontier_with_unchanged_revision_never_reserves_or_promotes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let binding = export_binding(&store);
    let bytes = hex_blob(BASE);
    let verified = verify_account_backup(&bytes, owner()).unwrap();
    let before = store.own_account_backup_versions().state(owner()).unwrap();
    let revision = store.account_views().evidence_revision(owner()).unwrap();
    let write = store.database().begin_write().unwrap();
    let mut changed = vec![0, 1, 0, 1];
    changed.extend_from_slice(&[99; 32]);
    write
        .open_table(schema::GOVERNANCE_FRONTIER)
        .unwrap()
        .insert(owner().as_bytes().as_slice(), changed.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert_eq!(
        store.account_views().evidence_revision(owner()).unwrap(),
        revision
    );
    assert!(matches!(
        store
            .own_account_backup_versions()
            .reserve_export(&binding, 0),
        Err(OwnAccountBackupVersionError::StaleSnapshot)
    ));
    assert!(matches!(
        store
            .own_account_backup_versions()
            .observe_export_signed_floor(&binding, &verified),
        Err(OwnAccountBackupVersionError::StaleSnapshot)
    ));
    let called = std::cell::Cell::new(false);
    assert!(matches!(
        store
            .own_account_backup_versions()
            .promote_current_export(&binding, &verified, || {
                called.set(true);
                Ok(())
            }),
        Err(OwnAccountBackupVersionError::StaleSnapshot)
    ));
    assert!(!called.get());
    assert_eq!(
        store.own_account_backup_versions().state(owner()).unwrap(),
        before
    );
}

#[test]
fn file_promotion_runs_without_holding_the_store_writer() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Some(dir.path())).unwrap());
    let bytes = hex_blob(BASE);
    let verified = verify_account_backup(&bytes, owner()).unwrap();
    let binding = export_binding(&store);
    store
        .own_account_backup_versions()
        .observe_export_signed_floor(&binding, &verified)
        .unwrap();
    let before = store.own_account_backup_versions().state(owner()).unwrap();
    // The promoter waits for a store write on another thread: with the writer held across the
    // move, that write would only start after the promoter gave up.
    let reserved = store
        .own_account_backup_versions()
        .promote_current_export(&binding, &verified, || {
            let (sent, received) = std::sync::mpsc::channel();
            let writer = Arc::clone(&store);
            std::thread::spawn(move || {
                let reserved = writer
                    .own_account_backup_versions()
                    .reserve(owner(), device(5));
                let _ = sent.send(reserved);
            });
            received
                .recv_timeout(std::time::Duration::from_secs(60))
                .map_err(|_| std::io::Error::other("the store writer was held"))
        })
        .unwrap()
        .unwrap();
    assert_eq!(reserved.counter, before.reserved_counter + 1);
    assert_eq!(
        store.own_account_backup_versions().state(owner()).unwrap(),
        OwnAccountBackupVersionState {
            reserved_counter: reserved.counter,
            signed_floor: before.signed_floor,
            adopted_floor: before.adopted_floor,
        }
    );
}

/// #58/#59 review A: an offered (observed) copy never raises the adopted floor; an adoption
/// or an own export does, and it never goes down.
#[test]
fn fxa_a_bad_local_seal_is_isolated_and_preserved_on_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let identity = export_binding(&store).identity();
    let key = local_seal_key(identity);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::RESTORE_BACKUP_SEARCH)
        .unwrap()
        .insert(key.as_slice(), b"bad".as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(store);
    for _ in 0..2 {
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(store.local_identity().unwrap(), Some(identity));
        let state = store.own_account_backup_versions().state(owner()).unwrap();
        let read = store.database().begin_read().unwrap();
        let table = read.open_table(schema::RESTORE_BACKUP_SEARCH).unwrap();
        assert!(matches!(
            local_seal(&table, identity, state),
            Err(OwnAccountBackupVersionError::Corrupt)
        ));
        assert_eq!(table.get(key.as_slice()).unwrap().unwrap().value(), b"bad");
    }
}

#[test]
fn only_an_adoption_raises_the_adopted_floor() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let versions = store.own_account_backup_versions();
    let version = |counter| AccountBackupVersion {
        counter,
        author_device_id: device(5),
    };
    assert_eq!(versions.state(owner()).unwrap().adopted_floor, None);
    // A copy merely offered during a restore raises the signed floor only.
    observe(&store, BASE).unwrap();
    assert!(versions.state(owner()).unwrap().signed_floor.is_some());
    assert_eq!(versions.state(owner()).unwrap().adopted_floor, None);
    versions.observe_adopted(owner(), version(3)).unwrap();
    versions.observe_adopted(owner(), version(2)).unwrap();
    let state = versions.state(owner()).unwrap();
    assert_eq!(state.adopted_floor, Some(version(3)));
    assert!(state.reserved_counter >= 3);
    let reopened = decode_state(&encode_state(state)).unwrap();
    assert_eq!(reopened, state);
}
