//! Only signed public test vectors reach observe_signed_floor. Payload bytes in
//! these fixtures are deliberately not asserted to be valid account snapshots.
//! Vectors independently generated with hashlib, PyNaCl and BLAKE3.
use super::*;
use hub_crypto::{AccountMnemonic, account_backup::verify_account_backup};
use std::sync::Arc;

const BASE: &str = "48554241424b0001000000bd01482ae61b521ff1718b53d552e2b8f9cdff820d30caaa9f63f0f1645931cb0b4b0921212121212121212121212121212121212121212121212121212121212121210701000102030405060708090a0b0c0d0e0f10111213141516171dbb78744b053ba9f890cb867cd2bfa0b60aa5b1987c1327f546557cc0b99d6f1025f5da82c0cb4771fc7360dca4fd11ea1e01cfb4feb8e45378110fe58d29f21ccf2b224701e3195197adfcc60fd1ab7b80a84c1434a577557759ff13fd4b4f06c4bfd17e9fa07f8eb5c67d88e3b72db83c0c62de8ee4b227190c4aa358";
const TIE: &str = "48554241424b0001000000bd01482ae61b521ff1718b53d552e2b8f9cdff820d30caaa9f63f0f1645931cb0b4b0922222222222222222222222222222222222222222222222222222222222222220701000102030405060708090a0b0c0d0e0f10111213141516171db0b1782820fe028a913ad494aaa17bd6ca7268b378c5b052961c1f5e99a24d6e47b463a7a58c1fe8a7a51229936ad5d8aa671170073db95eb9b361c5fc368125cb2ed40330dfad76ae63f0e9731a3045de1996ba3945f02aea40cb99ba65450ec4bfd17e9fa07f8eb5c67d88e35af2dc7cea8c652e42d07474d9cd4e4f";
const NEXT: &str = "48554241424b0001000000bd01482ae61b521ff1718b53d552e2b8f9cdff820d30caaa9f63f0f1645931cb0b4b0a21212121212121212121212121212121212121212121212121212121212121210701000102030405060708090a0b0c0d0e0f10111213141516171dc2bea71db08354cf7076ca954979177b1396de34602e77e3d0e04e4fd5584ebf54b963d516f7c3270d2825f951d50e67be762a929857a28a4bee97f60dc64e6553ee695ca03f20721b19995f0b1782bae10d0f4a903780007706bae0a11d2f00c4bfd17e9fa07f8eb5c67d88e3aa537d999900ebc0c1d1c0d099d87a6d";
const CONFLICT: &str = "48554241424b0001000000bd01482ae61b521ff1718b53d552e2b8f9cdff820d30caaa9f63f0f1645931cb0b4b0921212121212121212121212121212121212121212121212121212121212121210701000102030405060708090a0b0c0d0e0f10111213141516171bd2ecc6c959c0c2869ffdee2476b9ff32e9d35600daaf82302a3fc027fbfc7dce2100e9b7027a46ec99cfaebb1aad30bbf42e3538adcc54366df04c38f333e99130ed90713645e4e623dbde6c447a0aff827d29d10d0b5476c41cd7b5417bd006caa8da7498e378d7a7c67930f0a28582b5b5b15d6be8cafcd7bcf7";
const MAX: &str = "48554241424b0001000000c601482ae61b521ff1718b53d552e2b8f9cdff820d30caaa9f63f0f1645931cb0b4bffffffffffffffffff0121212121212121212121212121212121212121212121212121212121212121210701000102030405060708090a0b0c0d0e0f10111213141516171de639a8a973d90b85e14b32b75118b5d88fd8d096dd1e70e2de81d1a53ee06a6591b0afb144c74a954a451b636be9749086e2e7d9d36a09a0c29ab4d82b6c5a8fd33ecfef6e5f342fe222aac131c4ad299974039f4e5868d785c01280fde2e40ec4bfd17e9fa07f8eb5c67d88e35f8b20fbff1d2802861aa8a0e46b0a71";

fn owner() -> AccountId {
    AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about")
        .unwrap().derive_root_signing_key().unwrap().account_id()
}
fn device(byte: u8) -> DeviceId {
    DeviceId::from_bytes([byte; 32])
}
fn hex_blob(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .chunks_exact(2)
        .map(|bytes| u8::from_str_radix(std::str::from_utf8(bytes).unwrap(), 16).unwrap())
        .collect()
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

#[test]
fn an_aborted_transaction_publishes_neither_reservation_nor_row() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    {
        let mut write = store.database().begin_write().unwrap();
        durable(&mut write).unwrap();
        reserve_in_write(&write, owner(), device(1)).unwrap();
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
fn additive_migration_preserves_existing_rows_and_retries_an_uncommitted_step() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    {
        let write = store.database().begin_write().unwrap();
        crate::schema_init::rewind_in_write(&write, 104);
        write
            .open_table(schema::LOCAL_DIAGNOSTICS)
            .unwrap()
            .insert(
                b"own-backup-migration-sentinel".as_slice(),
                b"preserved source bytes".as_slice(),
            )
            .unwrap();
        write.commit().unwrap();
    }
    drop(store);
    crate::schema_init::fail_next_migration();
    assert!(Store::open(Some(dir.path())).is_err());
    let store = Store::open(Some(dir.path())).unwrap();
    assert_eq!(crate::CURRENT_SCHEMA_VERSION, 109);
    assert_eq!(
        store.own_account_backup_versions().state(owner()).unwrap(),
        OwnAccountBackupVersionState::default()
    );
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::LOCAL_DIAGNOSTICS)
            .unwrap()
            .get(b"own-backup-migration-sentinel".as_slice())
            .unwrap()
            .unwrap()
            .value(),
        b"preserved source bytes".as_slice()
    );
    assert_eq!(
        read.open_table(schema::META)
            .unwrap()
            .get(schema::SCHEMA_VERSION_KEY)
            .unwrap()
            .unwrap()
            .value(),
        crate::CURRENT_SCHEMA_VERSION
    );
}
