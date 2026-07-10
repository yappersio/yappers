use hub_crypto::{
    AccountMnemonic, OsEntropy, UnlockThrottleV1, VaultError, VaultPassword, VaultRecordKindV1,
    VaultRecordV1,
};
use hub_store::{Store, VaultAccessError, VaultKey};
use std::sync::{Arc, Barrier};

const PHRASE: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

fn root_record(password: &VaultPassword) -> VaultRecordV1 {
    let mnemonic = AccountMnemonic::import(PHRASE).expect("mnemonic");
    VaultRecordV1::seal_root_password(&mnemonic, password, &mut OsEntropy).expect("seal root")
}

#[test]
fn vault_throttle_restart_and_serialized_transitions_preserve_backoff() {
    let temp = tempfile::tempdir().expect("tempdir");
    let password = VaultPassword::new("correct password");
    let wrong = VaultPassword::new("wrong password");
    let record = root_record(&password);
    let key = VaultKey::new(record.account_id(), VaultRecordKindV1::Root);
    let store = Store::open(Some(temp.path())).expect("store");
    let initial = store
        .vault()
        .create(&record, UnlockThrottleV1::default())
        .expect("create vault");
    assert_eq!(initial.revision(), 1);

    assert!(matches!(
        store.vault().unlock_root_password(key, &wrong, 1_000),
        Err(VaultAccessError::Vault(VaultError::UnlockFailed))
    ));
    let updated = store.vault().load(key).expect("first transition");
    assert_eq!(updated.revision(), 2);
    assert_eq!(updated.throttle().consecutive_failures(), 1);

    assert!(matches!(
        store.vault().unlock_root_password(key, &wrong, 2_000),
        Err(VaultAccessError::Vault(VaultError::UnlockFailed))
    ));
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen store");
    let persisted = reopened.vault().load(key).expect("load vault");
    assert_eq!(persisted.revision(), 3);
    assert_eq!(persisted.throttle().consecutive_failures(), 2);
    assert!(persisted.throttle().retry_not_before_ms() > 2_000);
}

#[test]
fn concurrent_unlocks_cannot_lose_a_throttle_transition() {
    let temp = tempfile::tempdir().expect("tempdir");
    let password = VaultPassword::new("concurrent password");
    let record = root_record(&password);
    let key = VaultKey::new(record.account_id(), VaultRecordKindV1::Root);
    let store = Arc::new(Store::open(Some(temp.path())).expect("store"));
    store
        .vault()
        .create(&record, UnlockThrottleV1::default())
        .expect("create vault");
    let barrier = Arc::new(Barrier::new(3));

    let handles: Vec<_> = (0..2)
        .map(|_| {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                store.vault().unlock_root_password(
                    key,
                    &VaultPassword::new("wrong concurrent password"),
                    10_000,
                )
            })
        })
        .collect();
    barrier.wait();
    let errors: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("join").unwrap_err())
        .collect();

    assert_eq!(
        errors
            .iter()
            .filter(|error| matches!(error, VaultAccessError::Vault(VaultError::UnlockFailed)))
            .count(),
        1
    );
    assert_eq!(
        errors
            .iter()
            .filter(|error| matches!(
                error,
                VaultAccessError::Vault(VaultError::UnlockThrottled { .. })
            ))
            .count(),
        1
    );
    let persisted = store.vault().load(key).expect("load throttle");
    assert_eq!(persisted.revision(), 2);
    assert_eq!(persisted.throttle().consecutive_failures(), 1);
}

#[test]
fn successful_unlock_returns_only_after_reset_is_durable() {
    let temp = tempfile::tempdir().expect("tempdir");
    let password = VaultPassword::new("session password");
    let record = root_record(&password);
    let key = VaultKey::new(record.account_id(), VaultRecordKindV1::Root);
    let store = Store::open(Some(temp.path())).expect("store");
    store
        .vault()
        .create(&record, UnlockThrottleV1::default())
        .expect("create vault");
    assert!(matches!(
        store.vault().unlock_root_password(
            key,
            &VaultPassword::new("wrong session password"),
            20_000,
        ),
        Err(VaultAccessError::Vault(VaultError::UnlockFailed))
    ));

    let session = store
        .vault()
        .unlock_root_password(key, &password, 21_000)
        .expect("unlock");
    let persisted = store.vault().load(key).expect("durable reset");
    assert_eq!(persisted.revision(), 3);
    assert_eq!(persisted.throttle(), UnlockThrottleV1::default());
    session.lock();
}

#[test]
fn vault_upgrade_atomicity_replaces_legacy_record_and_resets_throttle() {
    let temp = tempfile::tempdir().expect("tempdir");
    let password = VaultPassword::new("fixture password");
    let legacy_bytes = decode_hex(include_str!(
        "../../../testdata/crypto-v1/vault-password-legacy-v1.hex"
    ));
    let record = VaultRecordV1::decode(&legacy_bytes).expect("legacy fixture");
    assert!(record.password_upgrade_required());
    let key = VaultKey::new(record.account_id(), VaultRecordKindV1::Root);
    let store = Store::open(Some(temp.path())).expect("store");
    store
        .vault()
        .create(&record, UnlockThrottleV1::default())
        .expect("create vault");

    assert!(matches!(
        store
            .vault()
            .unlock_root_password(key, &VaultPassword::new("wrong"), 5_000),
        Err(VaultAccessError::Vault(VaultError::UnlockFailed))
    ));
    assert!(
        store
            .vault()
            .upgrade_password(key, &password, 6_000, &mut OsEntropy)
            .expect("durable upgrade")
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let persisted = reopened.vault().load(key).expect("load vault");
    assert_eq!(persisted.revision(), 3);
    assert_eq!(persisted.throttle(), UnlockThrottleV1::default());
    assert!(
        !reopened
            .vault()
            .upgrade_password(key, &password, 7_000, &mut OsEntropy)
            .expect("upgrade is already current")
    );
    reopened
        .vault()
        .unlock_root_password(key, &password, 7_000)
        .expect("upgraded record unlocks")
        .lock();
}

fn decode_hex(value: &str) -> Vec<u8> {
    let digits: Vec<_> = value
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    assert_eq!(digits.len() % 2, 0, "hex fixture width");
    digits
        .chunks_exact(2)
        .map(|pair| (hex_nibble(pair[0]) << 4) | hex_nibble(pair[1]))
        .collect()
}

fn hex_nibble(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        _ => panic!("invalid hex fixture"),
    }
}

#[test]
fn interrupted_temp_write_leaves_complete_old_bundle_visible() {
    let temp = tempfile::tempdir().expect("tempdir");
    let password = VaultPassword::new("temp interruption password");
    let record = root_record(&password);
    let key = VaultKey::new(record.account_id(), VaultRecordKindV1::Root);
    let store = Store::open(Some(temp.path())).expect("store");
    let initial = store
        .vault()
        .create(&record, UnlockThrottleV1::default())
        .expect("create vault");
    drop(store);

    let vault_file = std::fs::read_dir(temp.path().join("vault"))
        .expect("vault dir")
        .map(|entry| entry.expect("entry").path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "vault")
        })
        .expect("vault file");
    std::fs::write(
        vault_file.with_extension("vault.tmp"),
        b"partial replacement",
    )
    .expect("partial temp");

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let persisted = reopened.vault().load(key).expect("old bundle survives");
    assert_eq!(persisted.revision(), initial.revision());
    assert_eq!(persisted.account_id(), record.account_id());
    assert_eq!(persisted.kind(), VaultRecordKindV1::Root);
}

#[cfg(windows)]
#[test]
fn windows_dpapi_vault_unlocks_after_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mnemonic = AccountMnemonic::import(PHRASE).expect("mnemonic");
    let record = VaultRecordV1::seal_root_windows(&mnemonic, &mut OsEntropy).expect("DPAPI seal");
    let key = VaultKey::new(record.account_id(), VaultRecordKindV1::Root);
    let store = Store::open(Some(temp.path())).expect("store");
    store
        .vault()
        .create(&record, UnlockThrottleV1::default())
        .expect("create DPAPI vault");
    drop(store);

    Store::open(Some(temp.path()))
        .expect("reopen")
        .vault()
        .unlock_root_windows(key)
        .expect("DPAPI unlock")
        .lock();
}
