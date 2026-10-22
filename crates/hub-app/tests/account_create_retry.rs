//! Code review C2-01: a failed pre-install create is retryable once its I/O cause clears.
use hub_app::{HubApp, InitialVaultProtector};
use hub_crypto::VaultPassword;

#[test]
fn create_retries_after_preinstall_journal_io_failure() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("create retry password");

    // A deterministic local I/O failure, confined to the disposable data directory:
    // the journal's stale-temp cleanup cannot remove a directory as a file.
    // The create path has already committed its backup reminder by that point.
    let blocked_temp = directory.path().join("identity-init.pending.tmp");
    std::fs::create_dir(&blocked_temp).unwrap();
    let first = app.create_account(InitialVaultProtector::Password(&password));
    assert!(
        first.is_err(),
        "the injected pre-install I/O failure must occur"
    );
    assert!(app.store().local_identity().unwrap().is_none());
    // Nothing was installed, so the attempt's backup reminder went with it.
    assert!(!directory.path().join("account-backup.pending").exists());
    assert!(!directory.path().join("identity-init.pending").exists());

    // The external cause has been resolved; retry the same public onboarding action.
    std::fs::remove_dir(&blocked_temp).unwrap();
    let retry = app.create_account(InitialVaultProtector::Password(&password));
    assert!(
        retry.is_ok(),
        "a pre-install failure must not require an app restart before create can retry: {retry:?}"
    );
}
