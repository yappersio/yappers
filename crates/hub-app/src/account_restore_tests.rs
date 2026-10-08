use crate::{AccountRestoreOutcome, AccountRestorePhase, HubApp, InitialVaultProtector};
use hub_crypto::{AccountMnemonic, VaultPassword};

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[test]
fn recovery_words_stage_restart_safe_credentials_without_authorizing_a_competing_root() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("staged restore fixture");
    let result = app
        .import_account(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    let AccountRestoreOutcome::Pending(status) = result else {
        panic!("word restore without history must be pending");
    };
    let expected = AccountMnemonic::import(WORDS)
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
        .account_id();
    assert_eq!(status.account_id, expected);
    assert_eq!(status.phase, AccountRestorePhase::Pending);
    assert!(!status.retrying);
    assert!(app.store().local_identity().unwrap().is_none());
    assert!(
        app.store()
            .governance()
            .frontier(expected)
            .unwrap()
            .is_empty()
    );
    assert_eq!(app.account_restore_status().unwrap(), Some(status.clone()));
    let pending = app.store().pending_restore_material().unwrap().unwrap();
    assert!(!format!("{status:?}").contains(WORDS));
    assert!(!format!("{:?}", pending.root_vault()).contains(WORDS));
    assert!(
        app.create_account(InitialVaultProtector::Password(&password))
            .is_err()
    );
    assert!(
        app.import_account(WORDS, InitialVaultProtector::Password(&password))
            .is_err()
    );
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(reopened.account_restore_status().unwrap(), Some(status));
    assert!(reopened.store().local_identity().unwrap().is_none());
    assert!(
        reopened
            .store()
            .governance()
            .frontier(expected)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        reopened
            .store()
            .pending_restore_material()
            .unwrap()
            .unwrap()
            .nonce(),
        pending.nonce()
    );
}

#[cfg(windows)]
#[tokio::test]
async fn platform_word_restore_returns_pending_instead_of_an_initialized_account() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let result = app.import_account_platform_user(WORDS, None).await.unwrap();
    assert!(result.account().is_none());
    assert!(!result.is_ready());
    let pending = result.pending().unwrap();
    assert_eq!(pending.phase, AccountRestorePhase::Pending);
    assert!(!pending.retrying);
    assert!(app.store().local_identity().unwrap().is_none());
    assert!(
        app.store()
            .governance()
            .frontier(pending.account_id)
            .unwrap()
            .is_empty()
    );
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert!(reopened.account_restore_status().unwrap().is_some());
    assert!(reopened.activate_local_account().unwrap().is_none());
}
