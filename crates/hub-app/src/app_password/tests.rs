use std::path::Path;

use hub_crypto::VaultPassword;

use super::*;
use crate::{InitialVaultProtector, LocalDeviceUnlockError};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

fn password(value: &str) -> VaultPassword {
    VaultPassword::new(value)
}

/// An account whose device (and root) vault the sync initializer sealed
/// with `value`, reopened as a fresh process would see it.
fn password_account(directory: &Path, value: &str) -> (HubApp, LocalIdentity) {
    let identity = {
        let app = HubApp::open(Some(directory)).unwrap();
        let outcome = app
            .create_account(InitialVaultProtector::Password(&password(value)))
            .unwrap();
        outcome.account().identity()
    };
    (HubApp::open(Some(directory)).unwrap(), identity)
}

fn reopen(directory: &Path) -> HubApp {
    HubApp::open(Some(directory)).unwrap()
}

fn assert_device_opens(app: &HubApp, identity: LocalIdentity) {
    let device = app.unlock_local_device_windows().unwrap();
    assert_eq!(device.identity(), identity);
    device.lock();
}

#[tokio::test]
async fn startup_with_a_sealed_vault_refuses_every_device_unlock_until_the_password() {
    let directory = tempfile::tempdir().unwrap();
    let (app, identity) = password_account(directory.path(), "startup password");

    let status = app.app_password_status().unwrap();
    assert!(status.password_set());
    assert!(status.keys_sealed());
    assert!(matches!(
        app.unlock_local_device_platform_user().await,
        Err(LocalDeviceUnlockError::AppPasswordLocked)
    ));
    assert!(matches!(
        app.unlock_local_device_windows(),
        Err(LocalDeviceUnlockError::AppPasswordLocked)
    ));

    app.unlock_app_password(password("startup password"), 1_000)
        .await
        .unwrap();
    assert!(!app.app_password_status().unwrap().keys_sealed());
    assert_device_opens(&app, identity);
    let platform = app.unlock_local_device_platform_user().await.unwrap();
    assert_eq!(platform.identity(), identity);
    platform.lock();
    // Every unlock hands out its own copy: the open vault stays open.
    assert_device_opens(&app, identity);
}

#[tokio::test]
async fn wrong_app_password_backs_off_and_the_backoff_survives_a_restart() {
    let directory = tempfile::tempdir().unwrap();
    let (app, identity) = password_account(directory.path(), "right password");

    assert!(matches!(
        app.unlock_app_password(password("wrong password"), 10_000)
            .await,
        Err(AppPasswordError::Wrong {
            retry_at_ms: 10_250,
        })
    ));
    assert!(matches!(
        app.unlock_app_password(password("right password"), 10_100)
            .await,
        Err(AppPasswordError::Throttled {
            retry_at_ms: 10_250,
        })
    ));
    assert!(app.app_password_status().unwrap().keys_sealed());
    drop(app);

    let app = reopen(directory.path());
    assert_eq!(
        app.app_password_status().unwrap().retry_not_before_ms(),
        10_250
    );
    assert!(matches!(
        app.unlock_app_password(password("right password"), 10_200)
            .await,
        Err(AppPasswordError::Throttled {
            retry_at_ms: 10_250,
        })
    ));
    assert!(matches!(
        app.unlock_app_password(password("wrong again"), 10_250)
            .await,
        Err(AppPasswordError::Wrong {
            retry_at_ms: 10_750,
        })
    ));
    app.unlock_app_password(password("right password"), 10_750)
        .await
        .unwrap();
    let status = app.app_password_status().unwrap();
    assert!(!status.keys_sealed());
    assert_eq!(status.retry_not_before_ms(), 0);
    assert_device_opens(&app, identity);
}

#[tokio::test]
async fn changing_the_app_password_needs_the_current_one_and_unlocks_only_with_the_new() {
    let directory = tempfile::tempdir().unwrap();
    let (app, identity) = password_account(directory.path(), "first password");

    assert!(matches!(
        app.set_app_password(None, password("second password"), 1_000)
            .await,
        Err(AppPasswordError::CurrentRequired)
    ));
    assert!(matches!(
        app.set_app_password(
            Some(password("not the first")),
            password("second password"),
            1_000,
        )
        .await,
        Err(AppPasswordError::Wrong { .. })
    ));
    app.set_app_password(
        Some(password("first password")),
        password("second password"),
        2_000,
    )
    .await
    .unwrap();
    // The change leaves the vault open for the running process.
    assert!(!app.app_password_status().unwrap().keys_sealed());
    assert_device_opens(&app, identity);
    drop(app);

    let app = reopen(directory.path());
    assert!(app.app_password_status().unwrap().keys_sealed());
    assert!(matches!(
        app.unlock_app_password(password("first password"), 3_000)
            .await,
        Err(AppPasswordError::Wrong { .. })
    ));
    app.unlock_app_password(password("second password"), 4_000)
        .await
        .unwrap();
    assert_device_opens(&app, identity);
}

#[tokio::test]
async fn an_interrupted_password_change_leaves_a_vault_the_old_or_new_password_opens() {
    for (stage, opens, refused) in [
        (ResealStage::Sealed, "old password", "new password"),
        (ResealStage::Replaced, "new password", "old password"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let (app, identity) = password_account(directory.path(), "old password");
        interrupt_app_password_reseal_at(identity.account_id(), stage);
        assert!(
            app.set_app_password(
                Some(password("old password")),
                password("new password"),
                1_000,
            )
            .await
            .is_err()
        );
        drop(app);

        let app = reopen(directory.path());
        let status = app.app_password_status().unwrap();
        assert!(status.password_set() && status.keys_sealed(), "{stage:?}");
        app.unlock_app_password(password(opens), 2_000)
            .await
            .unwrap();
        assert_device_opens(&app, identity);
        assert!(
            matches!(
                app.unlock_app_password(password(refused), 3_000).await,
                Err(AppPasswordError::Wrong { .. })
            ),
            "{stage:?}"
        );
    }
}

#[tokio::test]
async fn two_devices_of_one_account_keep_their_own_app_passwords() {
    let first_directory = tempfile::tempdir().unwrap();
    let second_directory = tempfile::tempdir().unwrap();
    let mut identities = Vec::new();
    for (directory, value) in [
        (first_directory.path(), "first device password"),
        (second_directory.path(), "second device password"),
    ] {
        let app = HubApp::open(Some(directory)).unwrap();
        let outcome = app
            .create_seeded_account_fixture(
                MNEMONIC,
                InitialVaultProtector::Password(&password(value)),
            )
            .unwrap();
        identities.push(outcome.account().identity());
    }
    assert_eq!(identities[0].account_id(), identities[1].account_id());
    assert_ne!(identities[0].device_id(), identities[1].device_id());

    let first = reopen(first_directory.path());
    let second = reopen(second_directory.path());
    assert!(matches!(
        first
            .unlock_app_password(password("second device password"), 1_000)
            .await,
        Err(AppPasswordError::Wrong { .. })
    ));
    second
        .unlock_app_password(password("second device password"), 1_000)
        .await
        .unwrap();
    assert!(first.app_password_status().unwrap().keys_sealed());
    assert!(!second.app_password_status().unwrap().keys_sealed());
    first
        .unlock_app_password(password("first device password"), 2_000)
        .await
        .unwrap();
    assert_device_opens(&first, identities[0]);
    assert_device_opens(&second, identities[1]);
}

#[test]
fn an_unavailable_keystore_is_its_own_error() {
    assert!(matches!(
        keystore_error(VaultError::ProtectorUnavailable),
        AppPasswordError::KeystoreUnavailable
    ));
    assert!(matches!(
        keystore_error(VaultError::ProtectionFailed),
        AppPasswordError::KeystoreFailed
    ));
    assert!(matches!(
        keystore_error(VaultError::InvalidRecord),
        AppPasswordError::Vault(VaultError::InvalidRecord)
    ));
}

#[test]
fn app_password_status_needs_an_account() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(matches!(
        app.app_password_status(),
        Err(AppPasswordError::AccountNotInitialized)
    ));
}

#[cfg(windows)]
mod windows {
    use super::*;

    fn platform_account(directory: &Path) -> (HubApp, LocalIdentity) {
        let app = HubApp::open(Some(directory)).unwrap();
        let identity = app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap()
            .account()
            .identity();
        (app, identity)
    }

    /// The former Android initializer sealed both vaults with the password.
    /// The root must become independently readable before a device reseal;
    /// otherwise a crash or a later password change strands its authority.
    #[tokio::test]
    async fn legacy_password_root_migrates_before_device_reseal_interruption() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let old = password("legacy root password");
        let identity = app
            .create_account(InitialVaultProtector::Password(&old))
            .unwrap()
            .account()
            .identity();
        let root_key = VaultKey::new(identity.account_id(), VaultRecordKind::Root);
        let device = app.unlock_local_device_password(&old, 1_000).unwrap();
        assert_eq!(device.identity(), identity);
        device.lock();
        let root = app
            .store()
            .vault()
            .unlock_root_password(root_key, &old, 1_000)
            .unwrap();
        app.migrate_legacy_password_root(identity, &root)
            .await
            .unwrap();
        root.lock();
        assert_eq!(
            app.store().vault().load(root_key).unwrap().protector_kind(),
            VaultProtectorKind::WindowsUserDpapi
        );
        interrupt_app_password_reseal_at(identity.account_id(), ResealStage::Sealed);
        assert!(
            app.set_app_password(
                Some(password("legacy root password")),
                password("different device password"),
                2_000
            )
            .await
            .is_err()
        );
        drop(app);
        let app = reopen(directory.path());
        app.unlock_local_root_platform_user().await.unwrap().lock();
        app.unlock_local_device_password(&password("legacy root password"), 3_000)
            .unwrap()
            .lock();
        app.set_app_password(
            Some(password("legacy root password")),
            password("different device password"),
            4_000,
        )
        .await
        .unwrap();
        drop(app);
        let app = reopen(directory.path());
        app.unlock_app_password(password("different device password"), 5_000)
            .await
            .unwrap();
        app.unlock_local_root_platform_user().await.unwrap().lock();
        app.remove_app_password(password("different device password"), 6_000)
            .await
            .unwrap();
        drop(app);
        let app = reopen(directory.path());
        app.unlock_local_root_platform_user().await.unwrap().lock();
        app.unlock_local_device_platform_user()
            .await
            .unwrap()
            .lock();
    }

    #[tokio::test]
    async fn set_change_and_remove_each_unlock_with_their_own_protector() {
        let directory = tempfile::tempdir().unwrap();
        let (app, identity) = platform_account(directory.path());
        let status = app.app_password_status().unwrap();
        assert!(!status.password_set() && !status.keys_sealed());
        assert!(matches!(
            app.unlock_app_password(password("none yet"), 1_000).await,
            Err(AppPasswordError::NotSet)
        ));
        assert!(matches!(
            app.remove_app_password(password("none yet"), 1_000).await,
            Err(AppPasswordError::NotSet)
        ));
        assert!(matches!(
            app.set_app_password(Some(password("none yet")), password("first"), 1_000)
                .await,
            Err(AppPasswordError::NotSet)
        ));

        app.set_app_password(None, password("first"), 1_000)
            .await
            .unwrap();
        let status = app.app_password_status().unwrap();
        assert!(status.password_set() && !status.keys_sealed());
        assert_device_opens(&app, identity);
        drop(app);

        let app = reopen(directory.path());
        assert!(matches!(
            app.unlock_local_device_platform_user().await,
            Err(LocalDeviceUnlockError::AppPasswordLocked)
        ));
        app.unlock_app_password(password("first"), 2_000)
            .await
            .unwrap();
        assert_device_opens(&app, identity);
        app.set_app_password(Some(password("first")), password("second"), 3_000)
            .await
            .unwrap();
        drop(app);

        let app = reopen(directory.path());
        app.unlock_app_password(password("second"), 4_000)
            .await
            .unwrap();
        app.remove_app_password(password("second"), 5_000)
            .await
            .unwrap();
        let status = app.app_password_status().unwrap();
        assert!(!status.password_set() && !status.keys_sealed());
        assert_device_opens(&app, identity);
        drop(app);

        // Without a password the app works as it always did: the OS keystore
        // opens the device vault at every start.
        let app = reopen(directory.path());
        assert!(!app.app_password_status().unwrap().keys_sealed());
        let device = app.unlock_local_device_platform_user().await.unwrap();
        assert_eq!(device.identity(), identity);
        device.lock();
    }

    #[tokio::test]
    async fn an_interrupted_set_or_remove_leaves_a_vault_the_keystore_or_password_opens() {
        for stage in [ResealStage::Sealed, ResealStage::Replaced] {
            let directory = tempfile::tempdir().unwrap();
            let (app, identity) = platform_account(directory.path());
            interrupt_app_password_reseal_at(identity.account_id(), stage);
            assert!(
                app.set_app_password(None, password("new"), 1_000)
                    .await
                    .is_err()
            );
            drop(app);
            let app = reopen(directory.path());
            let sealed = stage == ResealStage::Replaced;
            assert_eq!(app.app_password_status().unwrap().password_set(), sealed);
            if sealed {
                app.unlock_app_password(password("new"), 2_000)
                    .await
                    .unwrap();
            }
            assert_device_opens(&app, identity);

            if !sealed {
                app.set_app_password(None, password("new"), 2_000)
                    .await
                    .unwrap();
            }
            interrupt_app_password_reseal_at(identity.account_id(), stage);
            assert!(
                app.remove_app_password(password("new"), 3_000)
                    .await
                    .is_err()
            );
            drop(app);
            let app = reopen(directory.path());
            let still_sealed = stage == ResealStage::Sealed;
            assert_eq!(
                app.app_password_status().unwrap().password_set(),
                still_sealed
            );
            if still_sealed {
                app.unlock_app_password(password("new"), 4_000)
                    .await
                    .unwrap();
            }
            assert_device_opens(&app, identity);
        }
    }

    #[tokio::test]
    async fn an_account_created_or_imported_with_a_password_starts_open_and_reopens_sealed() {
        let created_directory = tempfile::tempdir().unwrap();
        let imported_directory = tempfile::tempdir().unwrap();
        let chosen = password("onboarding password");
        let created = HubApp::open(Some(created_directory.path())).unwrap();
        let created_identity = created
            .create_account_platform_user(Some(&chosen))
            .await
            .unwrap()
            .account()
            .identity();
        let imported = HubApp::open(Some(imported_directory.path())).unwrap();
        let imported_identity = imported
            .create_seeded_account_platform_fixture(MNEMONIC, Some(&chosen))
            .await
            .unwrap()
            .account()
            .identity();

        for (app, identity, directory) in [
            (created, created_identity, created_directory.path()),
            (imported, imported_identity, imported_directory.path()),
        ] {
            let status = app.app_password_status().unwrap();
            assert!(status.password_set() && !status.keys_sealed());
            assert_device_opens(&app, identity);
            drop(app);

            let app = reopen(directory);
            assert!(app.app_password_status().unwrap().keys_sealed());
            // The root vault stays with the OS keystore.
            if app.has_local_root(identity.account_id()).unwrap() {
                app.unlock_local_root_platform_user().await.unwrap().lock();
            }
            app.unlock_app_password(password("onboarding password"), 1_000)
                .await
                .unwrap();
            assert_device_opens(&app, identity);
        }
    }
}
