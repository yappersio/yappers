use hub_crypto::{
    AccountMnemonic, OsEntropy, UnlockThrottle, VaultPassword, VaultRecord, VaultRecordKind,
};
use hub_store::{Store, StoreError, VaultKey};

const PHRASE: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[test]
fn corrupt_vault_files_fail_typed_and_the_store_still_opens() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mnemonic = AccountMnemonic::import(PHRASE).expect("mnemonic");
    let record = VaultRecord::seal_root_password(
        &mnemonic,
        &VaultPassword::new("corruption password"),
        &mut OsEntropy,
    )
    .expect("record");
    let key = VaultKey::new(record.account_id(), VaultRecordKind::Root);
    let store = Store::open(Some(temp.path())).expect("store");
    store
        .vault()
        .create(&record, UnlockThrottle::default())
        .expect("create vault");
    drop(store);

    let vault_file = only_vault_file(temp.path());
    let original = std::fs::read(&vault_file).expect("read original");
    let cases = [
        vec![0_u8; 7],
        {
            let mut bytes = original.clone();
            bytes[0] ^= 0xff;
            bytes
        },
        {
            let mut bytes = original.clone();
            bytes.extend_from_slice(b"trailing");
            bytes
        },
        vec![0_u8; 17 * 1024],
    ];

    for malformed in cases {
        std::fs::write(&vault_file, malformed).expect("write malformed");
        let reopened = Store::open(Some(temp.path())).expect("database remains openable");
        let error = reopened.vault().load(key).unwrap_err();
        assert!(matches!(
            error,
            StoreError::VaultCorrupt { .. } | StoreError::VaultCodec(_)
        ));
        drop(reopened);
        std::fs::write(&vault_file, &original).expect("restore original");
    }

    // A bundle whose format-version field is past this build's level is a newer app's or a
    // damaged field: it reads as unreadable, not as damage, and Start fresh is offered behind a
    // second confirmation (D9a).
    for extra in [0, 32 * 1024] {
        let mut newer = original.clone();
        newer[8..10].copy_from_slice(&2_u16.to_be_bytes());
        newer.resize(newer.len() + extra, 0);
        std::fs::write(&vault_file, &newer).expect("write newer");
        let reopened = Store::open(Some(temp.path())).expect("database remains openable");
        let error = reopened.vault().load(key).unwrap_err();
        assert!(
            matches!(error, StoreError::VersionUnreadable(_)),
            "{error:?}"
        );
        assert_eq!(std::fs::read(&vault_file).expect("read newer"), newer);
        drop(reopened);
    }
    std::fs::write(&vault_file, &original).expect("restore original");

    let reopened = Store::open(Some(temp.path())).expect("final reopen");
    assert_eq!(reopened.vault().load(key).unwrap().revision(), 1);
}

fn only_vault_file(data_dir: &std::path::Path) -> std::path::PathBuf {
    std::fs::read_dir(data_dir.join("vault"))
        .expect("vault dir")
        .map(|entry| entry.expect("entry").path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "vault")
        })
        .expect("vault file")
}
