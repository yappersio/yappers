use std::{path::Path, sync::Arc};

use hub_crypto::{
    AccountMnemonic, DeviceRecoveryMaterial, VaultPassword, VaultProtectorKind, VaultRecordKind,
};
use hub_net::EndpointMode;

use super::*;
use crate::{AccountProtocolServer, InitialVaultProtector, LocalDeviceUnlockError};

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
            .create_seeded_account_fixture(
                MNEMONIC,
                InitialVaultProtector::Password(&password(value)),
            )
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

#[tokio::test]
async fn a_start_with_a_password_reads_the_recovery_material_from_the_device_vault() {
    let directory = tempfile::tempdir().unwrap();
    let (app, _identity) = password_account(directory.path(), "recovery password");
    let derived =
        DeviceRecoveryMaterial::derive_from_mnemonic(&AccountMnemonic::import(MNEMONIC).unwrap())
            .unwrap();
    app.unlock_app_password(password("recovery password"), 1_000)
        .await
        .unwrap();
    let device = app.unlock_local_device_platform_user().await.unwrap();
    assert_eq!(device.vault().recovery_material(), Some(&derived));
    device.lock();
    drop(app);

    let app = reopen(directory.path());
    hub_crypto::reset_vault_open_counts_for_test();
    app.unlock_app_password(password("recovery password"), 2_000)
        .await
        .unwrap();
    let server = AccountProtocolServer::start(Arc::new(app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let (root_opens, device_opens) = hub_crypto::vault_open_counts_for_test();
    assert_eq!(root_opens, 0, "a start never opens the root");
    assert_eq!(device_opens, 1, "the app password opens the device once");
    assert_eq!(
        server.recovery_context().unwrap().material(),
        derived.recovery_material()
    );
    server.shutdown().await.unwrap();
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
        // Both vaults moved: the OS keystore no longer opens the words.
        let root_key = VaultKey::new(identity.account_id(), VaultRecordKind::Root);
        let sealed_root = app.store().vault().load(root_key).unwrap();
        assert_eq!(
            sealed_root.protector_kind(),
            VaultProtectorKind::PasswordArgon2id
        );
        // The OS keystore entry this record used to have is gone: the record
        // itself is the password-sealed blob and no longer opens as DPAPI.
        assert!(matches!(
            sealed_root.record().unlock_root_windows(),
            Err(hub_crypto::VaultError::ProtectorMismatch)
        ));
        assert!(matches!(
            app.unlock_local_root_platform_user().await,
            Err(crate::LocalRootUnlockError::AppPasswordRequired)
        ));
        app.unlock_local_root_with_password(password("first"), 1_100)
            .await
            .unwrap()
            .lock();
        assert!(matches!(
            app.unlock_local_root_with_password(password("wrong"), 1_200)
                .await,
            Err(crate::LocalRootUnlockError::AppPassword(_))
        ));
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
        app.unlock_local_root_with_password(password("second"), 4_000)
            .await
            .unwrap()
            .lock();
        assert!(matches!(
            app.unlock_local_root_with_password(password("first"), 4_100)
                .await,
            Err(crate::LocalRootUnlockError::AppPassword(_))
        ));
        app.remove_app_password(password("second"), 5_000)
            .await
            .unwrap();
        let status = app.app_password_status().unwrap();
        assert!(!status.password_set() && !status.keys_sealed());
        assert_device_opens(&app, identity);
        assert_eq!(
            app.store().vault().load(root_key).unwrap().protector_kind(),
            VaultProtectorKind::WindowsUserDpapi
        );
        app.unlock_local_root_platform_user().await.unwrap().lock();
        // The old password no longer opens either vault.
        assert!(matches!(
            app.unlock_app_password(password("second"), 6_000).await,
            Err(AppPasswordError::NotSet)
        ));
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
    async fn a_crash_between_the_two_files_is_finished_at_the_next_start() {
        let directory = tempfile::tempdir().unwrap();
        let (app, identity) = platform_account(directory.path());
        interrupt_app_password_reseal_at(identity.account_id(), ResealStage::BetweenFiles);
        assert!(
            app.set_app_password(None, password("next start"), 1_000)
                .await
                .is_err()
        );
        assert!(
            app.store()
                .data_dir()
                .join(crate::app_password::SWAP_JOURNAL_FILE)
                .is_file(),
            "the journal covers the file that was not swapped"
        );
        drop(app);

        let app = reopen(directory.path());
        assert!(
            !app.store()
                .data_dir()
                .join(crate::app_password::SWAP_JOURNAL_FILE)
                .exists()
        );
        let status = app.app_password_status().unwrap();
        assert!(status.password_set() && status.keys_sealed());
        app.unlock_app_password(password("next start"), 2_000)
            .await
            .unwrap();
        assert_device_opens(&app, identity);
        app.unlock_local_root_with_password(password("next start"), 2_000)
            .await
            .unwrap()
            .lock();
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
            // The password sealed the root too, and the root is closed at start.
            if app.has_local_root(identity.account_id()).unwrap() {
                assert!(matches!(
                    app.unlock_local_root_platform_user().await,
                    Err(crate::LocalRootUnlockError::AppPasswordRequired)
                ));
                app.unlock_local_root_with_password(password("onboarding password"), 900)
                    .await
                    .unwrap()
                    .lock();
            }
            app.unlock_app_password(password("onboarding password"), 1_000)
                .await
                .unwrap();
            assert_device_opens(&app, identity);
        }
    }
}

#[tokio::test]
async fn authenticated_payload_damage_is_unreadable_not_a_bad_password() {
    let directory = tempfile::tempdir().unwrap();
    let (app, identity) = password_account(directory.path(), "right password");
    let key = device_key(identity);
    let sealed = app.store().vault().load(key).unwrap();
    let mut encoded = sealed.record().encode().unwrap();
    // Decode the record prefix, then the ciphertext length; change only its first payload byte.
    let (_, tail) = postcard::take_from_bytes::<(
        u16,
        hub_crypto::VaultRecordKind,
        hub_core::ids::AccountId,
        [u8; 24],
    )>(&encoded[8..])
    .unwrap();
    let (_, payload) = postcard::take_from_bytes::<u64>(tail).unwrap();
    let offset = encoded.len() - payload.len();
    encoded[offset] ^= 1;
    let damaged = hub_crypto::VaultRecord::decode(&encoded).unwrap();
    app.store()
        .vault()
        .replace_exact(&sealed, &damaged)
        .unwrap();
    assert!(matches!(
        app.unlock_app_password(password("right password"), 10_000)
            .await,
        Err(AppPasswordError::Vault(VaultError::InvalidPayload))
    ));
    let status = app.app_password_status().unwrap();
    assert!(status.keys_sealed());
    assert_eq!(
        app.store()
            .vault()
            .load(key)
            .unwrap()
            .throttle()
            .consecutive_failures(),
        0
    );
    assert!(matches!(
        app.unlock_app_password(password("wrong password"), 10_000)
            .await,
        Err(AppPasswordError::Wrong {
            retry_at_ms: 10_250
        })
    ));
    assert!(app.app_password_status().unwrap().keys_sealed());
}
