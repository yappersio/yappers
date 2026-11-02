//! Per-store root derivation opens the same recovery without exporting backup words.
use super::*;
#[test]
fn vault_derived_root_material_opens_only_its_original_store_record() {
    let fixture = Fixture::new();
    let account = fixture.local.account();
    let job = [8; 16];
    stage(&fixture, job, false, false);
    let service = Fixture::stores()[0];
    let root = fixture.local.mnemonic.derive_mailbox_root(service).unwrap();
    let opened = read_recovery_staged_with_root(&fixture.store, account, job, &root, |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    assert_eq!(
        opened.authority().manifest().unwrap(),
        fixture.local.manifest()
    );
    let before = fixture.store.persisted_rows_fingerprint().unwrap();
    let wrong = fixture
        .local
        .mnemonic
        .derive_mailbox_root(Fixture::stores()[1])
        .unwrap();
    assert!(
        read_recovery_staged_with_root(&fixture.store, account, job, &wrong, |_| Some(
            owner_service().public_key()
        ),)
        .is_err()
    );
    assert_eq!(fixture.store.persisted_rows_fingerprint().unwrap(), before);
}
