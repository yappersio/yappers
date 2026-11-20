use std::{path::Path, sync::Arc};

use hub_crypto::{AccountMnemonic, DeviceRecoveryMaterial, VaultPassword};
#[cfg(windows)]
use hub_crypto::{VaultProtectorKind, VaultRecord, VaultRecordKind};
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
    app.store().vault().reset_vault_open_counts_for_test();
    app.unlock_app_password(password("recovery password"), 2_000)
        .await
        .unwrap();
    let (root_opens, device_opens) = app.store().vault().vault_open_counts_for_test();
    assert_eq!(
        root_opens, 1,
        "the unlock opens the root once for its grants"
    );
    assert_eq!(device_opens, 1, "the app password opens the device once");
    // The start itself opens neither: it reads the recovery material from the
    // device vault the unlock opened.
    app.store().vault().reset_vault_open_counts_for_test();
    let app = Arc::new(app);
    let server = AccountProtocolServer::start(Arc::clone(&app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    assert_eq!(
        app.store().vault().vault_open_counts_for_test(),
        (0, 0),
        "a start never opens a vault"
    );
    assert_eq!(
        server.recovery_context().unwrap().material(),
        derived.recovery_material()
    );
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_password_unlock_issues_grants_and_holds_the_root_for_the_mailbox_resume() {
    let directory = tempfile::tempdir().unwrap();
    let (app, identity) = password_account(directory.path(), "unlock password");
    app.store().vault().reset_vault_open_counts_for_test();
    crate::account_restore::friends::reset_grant_issue_count_for_test();
    app.unlock_app_password(password("unlock password"), 1_000)
        .await
        .unwrap();
    assert_eq!(
        crate::account_restore::friends::grant_issue_count_for_test(),
        1,
        "the unlock signs the restore grants due now"
    );
    let (root_opens, _) = app.store().vault().vault_open_counts_for_test();
    assert_eq!(root_opens, 1, "the unlock opens the root once");
    assert!(
        app.app_password_open_root(identity.account_id())
            .unwrap()
            .is_some(),
        "the root stays held for the mailbox resume"
    );
    app.release_unlock_root();
    assert!(
        app.app_password_open_root(identity.account_id())
            .unwrap()
            .is_none(),
        "the unlock's hold closes the root when the resume ends"
    );
}

/// H1: a root the unlock holds open is still gated by the password; the open
/// copy is not a free pass.
#[tokio::test]
async fn an_open_root_is_still_refused_for_a_wrong_password() {
    let directory = tempfile::tempdir().unwrap();
    let (app, identity) = password_account(directory.path(), "right password");
    app.unlock_app_password(password("right password"), 1_000)
        .await
        .unwrap();
    assert!(
        app.app_password_open_root(identity.account_id())
            .unwrap()
            .is_some(),
        "the unlock holds the root open"
    );
    assert!(matches!(
        app.unlock_local_root_with_password(password("wrong password"), 1_100)
            .await,
        Err(crate::LocalRootUnlockError::AppPassword(
            AppPasswordError::Wrong { .. }
        ))
    ));
    app.unlock_local_root_with_password(password("right password"), 1_500)
        .await
        .unwrap()
        .lock();
}

/// Finding 8: two actions hold the root at once; the first to finish keeps
/// the other's copy, and the last closes it.
#[tokio::test]
async fn a_closing_restore_keeps_the_root_a_shown_code_holds() {
    let directory = tempfile::tempdir().unwrap();
    let (app, identity) = password_account(directory.path(), "shared root password");
    // The shown pairing code opens the root and holds it.
    app.open_local_root_with_password(password("shared root password"), 1_000)
        .await
        .unwrap()
        .lock();
    // A restore/approval opens the same root and ends while the code waits.
    app.open_local_root_with_password(password("shared root password"), 1_000)
        .await
        .unwrap()
        .lock();
    app.close_root_action();
    assert!(
        app.app_password_open_root(identity.account_id())
            .unwrap()
            .is_some(),
        "the restore's close keeps the shown code's root"
    );
    app.close_root_action();
    assert!(
        app.app_password_open_root(identity.account_id())
            .unwrap()
            .is_none(),
        "the last holder closes it"
    );
}

/// Finding 5: if the journal rename is lost with the power while the device
/// swap is durable, the next start neither bricks the device nor pretends the
/// new password opens the old root; the old root password still works and a
/// re-seal with only the new device password refuses cleanly.
#[tokio::test]
async fn a_lost_journal_with_the_device_swapped_recovers_with_the_old_root_password() {
    let directory = tempfile::tempdir().unwrap();
    let (app, identity) = password_account(directory.path(), "old password");
    interrupt_app_password_reseal_at(identity.account_id(), ResealStage::BetweenFiles);
    assert!(
        app.set_app_password(
            Some(password("old password")),
            password("new password"),
            1_000,
        )
        .await
        .is_err()
    );
    let journal = app.store().data_dir().join(SWAP_JOURNAL_FILE);
    assert!(journal.is_file(), "the crash point left the journal");
    // A power loss that drops the journal rename but keeps the device swap.
    std::fs::remove_file(&journal).unwrap();
    drop(app);

    let app = reopen(directory.path());
    assert!(!journal.exists());
    app.unlock_app_password(password("new password"), 2_000)
        .await
        .unwrap();
    assert_device_opens(&app, identity);
    app.close_app_password_root();
    assert!(
        matches!(
            app.unlock_local_root_with_password(password("new password"), 3_000)
                .await,
            Err(crate::LocalRootUnlockError::AppPassword(
                AppPasswordError::Wrong { .. }
            ))
        ),
        "the new password does not open the old root"
    );
    app.open_local_root_with_password(password("old password"), 4_500)
        .await
        .unwrap()
        .lock();
    app.close_app_password_root();
    assert!(
        matches!(
            app.set_app_password(
                Some(password("new password")),
                password("newer password"),
                5_000,
            )
            .await,
            Err(AppPasswordError::Wrong { .. })
        ),
        "a re-seal refuses cleanly until the old root password opens the root"
    );
    // Opening the root with the old password lets the re-seal take the newer
    // one over both vaults, so the state is recoverable.
    app.open_local_root_with_password(password("old password"), 5_400)
        .await
        .unwrap()
        .lock();
    app.set_app_password(
        Some(password("new password")),
        password("newer password"),
        5_500,
    )
    .await
    .unwrap();
    app.close_app_password_root();
    drop(app);
    let app = reopen(directory.path());
    app.unlock_app_password(password("newer password"), 6_000)
        .await
        .unwrap();
    assert_device_opens(&app, identity);
    app.close_app_password_root();
    app.unlock_local_root_with_password(password("newer password"), 6_100)
        .await
        .unwrap()
        .lock();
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
        // The unlock above holds the root open; a wrong entry must reach the
        // sealed record rather than the open copy.
        app.close_app_password_root();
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

    /// H1: an account whose root stays with the OS keystore still checks the
    /// app password before it hands that root out.
    #[tokio::test]
    async fn a_platform_root_still_checks_the_app_password() {
        let directory = tempfile::tempdir().unwrap();
        let (app, identity) = platform_account(directory.path());
        let device = app.unlock_local_device_platform_user().await.unwrap();
        let key = VaultKey::new(identity.account_id(), VaultRecordKind::Device);
        let sealed = app.store().vault().load(key).unwrap();
        let replacement = device
            .duplicate_vault_session()
            .unwrap()
            .seal_password(
                identity.account_id(),
                &password("device password"),
                &mut OsEntropy,
            )
            .unwrap();
        app.store()
            .vault()
            .replace_exact(&sealed, &replacement)
            .unwrap();
        device.lock();
        drop(app);

        let app = reopen(directory.path());
        assert!(app.app_password_status().unwrap().password_set());
        assert!(matches!(
            app.unlock_local_root_with_password(password("wrong password"), 2_000)
                .await,
            Err(crate::LocalRootUnlockError::AppPassword(
                AppPasswordError::Wrong { .. }
            ))
        ));
        app.unlock_local_root_with_password(password("device password"), 2_500)
            .await
            .unwrap()
            .lock();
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

    #[derive(Clone, Copy, Debug)]
    enum ResealOperation {
        Set,
        Change,
        Remove,
    }

    /// What the user is told, and what the next open must show.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Effect {
        /// The error left the old sealing in effect.
        OldOnError,
        /// The new device sealing is in effect; the journal finishes the root.
        NewPending,
        /// Both new sealings are in effect and no journal remains.
        NewComplete,
    }

    async fn assert_opens_with(app: &HubApp, identity: LocalIdentity, open_with: Option<&str>) {
        app.close_app_password_root();
        match open_with {
            Some(value) => {
                app.unlock_app_password(password(value), 5_000)
                    .await
                    .unwrap();
                app.close_app_password_root();
                let device = app.unlock_local_device_platform_user().await.unwrap();
                assert_eq!(device.identity(), identity);
                device.lock();
                app.unlock_local_root_with_password(password(value), 5_000)
                    .await
                    .unwrap()
                    .lock();
            }
            None => {
                assert!(!app.app_password_status().unwrap().password_set());
                let device = app.unlock_local_device_platform_user().await.unwrap();
                assert_eq!(device.identity(), identity);
                device.lock();
                app.unlock_local_root_platform_user().await.unwrap().lock();
            }
        }
        app.close_app_password_root();
    }

    /// Findings 1-2: a failed device swap returns an error and keeps the old
    /// password; a device swap that landed (or a failed root swap) is a
    /// pending success and the next open finishes the new password. A journal
    /// always keeps naming credentials that are not discarded.
    #[tokio::test]
    async fn a_failed_replace_leaves_the_password_the_user_was_told_in_effect() {
        for operation in [
            ResealOperation::Set,
            ResealOperation::Change,
            ResealOperation::Remove,
        ] {
            for (target, fault, effect) in [
                (
                    VaultRecordKind::Device,
                    SwapFault::BeforeLanding,
                    Effect::OldOnError,
                ),
                (
                    VaultRecordKind::Device,
                    SwapFault::AfterLanding,
                    Effect::NewPending,
                ),
                (
                    VaultRecordKind::Root,
                    SwapFault::BeforeLanding,
                    Effect::NewPending,
                ),
                (
                    VaultRecordKind::Root,
                    SwapFault::AfterLanding,
                    Effect::NewComplete,
                ),
            ] {
                let directory = tempfile::tempdir().unwrap();
                let (app, identity) = match operation {
                    ResealOperation::Set => platform_account(directory.path()),
                    ResealOperation::Change | ResealOperation::Remove => {
                        password_account(directory.path(), "old password")
                    }
                };
                assert!(
                    app.has_local_root(identity.account_id()).unwrap(),
                    "{operation:?} has a root"
                );
                hub_crypto::reset_platform_discard_calls_for_test();
                fail_next_vault_replace(identity.account_id(), target, fault);
                let result = match operation {
                    ResealOperation::Set => {
                        app.set_app_password(None, password("new password"), 1_000)
                            .await
                    }
                    ResealOperation::Change => {
                        app.set_app_password(
                            Some(password("old password")),
                            password("new password"),
                            1_000,
                        )
                        .await
                    }
                    ResealOperation::Remove => {
                        app.remove_app_password(password("old password"), 1_000)
                            .await
                    }
                };
                assert_eq!(
                    result.is_ok(),
                    effect != Effect::OldOnError,
                    "{operation:?} {target:?} {fault:?}: {result:?}"
                );
                let journal = app.store().data_dir().join(SWAP_JOURNAL_FILE);
                match effect {
                    Effect::OldOnError => {
                        assert!(!journal.exists(), "a failed device swap drops the journal");
                    }
                    Effect::NewPending => {
                        assert!(journal.is_file(), "{operation:?} {target:?}");
                        if matches!(operation, ResealOperation::Remove) {
                            let swap = read_swap_journal(app.store().data_dir()).unwrap().unwrap();
                            let device_new = VaultRecord::decode(&swap.device_new)
                                .unwrap()
                                .encode()
                                .unwrap();
                            let root_new = VaultRecord::decode(swap.root_new.as_ref().unwrap())
                                .unwrap()
                                .encode()
                                .unwrap();
                            let discarded = hub_crypto::platform_discard_calls_for_test();
                            assert!(
                                !discarded.contains(&device_new) && !discarded.contains(&root_new),
                                "a journal names these new credentials; they must not be discarded"
                            );
                        }
                    }
                    Effect::NewComplete => {
                        assert!(
                            !journal.exists(),
                            "a root swap that landed removes the journal"
                        );
                    }
                }
                drop(app);
                let app = reopen(directory.path());
                assert!(!journal.exists(), "the next open finishes or clears it");
                let open_with = match (operation, effect) {
                    (ResealOperation::Set, Effect::OldOnError) => None,
                    (ResealOperation::Change, Effect::OldOnError)
                    | (ResealOperation::Remove, Effect::OldOnError) => Some("old password"),
                    (ResealOperation::Remove, _) => None,
                    (_, Effect::NewPending | Effect::NewComplete) => Some("new password"),
                };
                assert_opens_with(&app, identity, open_with).await;
            }
        }
    }

    /// Finding 7: the old platform records a finished journal names lose their
    /// credentials before the journal goes away.
    #[tokio::test]
    async fn finishing_a_pending_reseal_discards_the_old_platform_credentials() {
        let directory = tempfile::tempdir().unwrap();
        let (app, identity) = platform_account(directory.path());
        interrupt_app_password_reseal_at(identity.account_id(), ResealStage::BetweenFiles);
        assert!(
            app.set_app_password(None, password("new password"), 1_000)
                .await
                .is_err()
        );
        let swap = read_swap_journal(app.store().data_dir()).unwrap().unwrap();
        let old_device = VaultRecord::decode(&swap.device_old)
            .unwrap()
            .encode()
            .unwrap();
        let old_root = VaultRecord::decode(swap.root_old.as_ref().unwrap())
            .unwrap()
            .encode()
            .unwrap();
        let journal = app.store().data_dir().join(SWAP_JOURNAL_FILE);
        hub_crypto::reset_platform_discard_calls_for_test();
        drop(app);

        let app = reopen(directory.path());
        assert!(!journal.exists(), "the finished journal is removed");
        let discarded = hub_crypto::platform_discard_calls_for_test();
        assert!(
            discarded.contains(&old_device) && discarded.contains(&old_root),
            "the old records' credentials are discarded before the journal"
        );
        assert_opens_with(&app, identity, Some("new password")).await;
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

/// H-A: the root an action takes from the copy the app password holds open starts its own
/// clock, so a pairing approval whose person compares the words for more than a minute after
/// typing the password is not refused as expired.
#[tokio::test]
async fn a_root_handed_out_of_the_open_copy_starts_its_own_unlock_clock() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.create_seeded_password_account_fixture(MNEMONIC, &password("action clock"));
    // The password was typed 61 seconds ago (the comparison took that long).
    app.backdate_open_root_for_test(std::time::Duration::from_secs(61));
    let root = app.unlock_local_root_platform_user().await.unwrap();
    assert!(
        root.unlocked_elapsed() < std::time::Duration::from_secs(60),
        "the handed-out root counts from the handout, not from the password entry: {:?}",
        root.unlocked_elapsed()
    );
    root.lock();
}

/// M-C: the Argon2 root unlock runs on the blocking pool; a single-worker runtime keeps
/// running its other tasks while the key is derived.
#[tokio::test(flavor = "current_thread")]
async fn a_password_root_unlock_leaves_the_runtime_free() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.create_seeded_password_account_fixture(MNEMONIC, &password("kdf off the runtime"));
    app.close_app_password_root();
    let ticks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let ticker = {
        let ticks = Arc::clone(&ticks);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                ticks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        })
    };
    tokio::task::yield_now().await;
    let before = ticks.load(std::sync::atomic::Ordering::SeqCst);
    let root = app
        .unlock_local_root_with_password(password("kdf off the runtime"), 1_000)
        .await
        .unwrap();
    let during = ticks.load(std::sync::atomic::Ordering::SeqCst) - before;
    ticker.abort();
    root.lock();
    assert!(
        during > 0,
        "the runtime ran nothing while the key was derived"
    );
}
