use std::{fmt::Debug, time::Duration};

use super::*;
use crate::command_error::CommandError;
use crate::network::DesktopNetworkConfig;
use crate::state::{NetworkStatus, StartupAccount, map_device_unlock_error};

fn assert_refused<T: Debug>(result: Result<T, DesktopStateError>, kind: AppLockErrorKind) {
    match result {
        Err(DesktopStateError::AppLock(actual)) if actual == kind => {}
        other => panic!("expected {kind:?}, got {other:?}"),
    }
}

async fn assert_device_opens(state: &DesktopState) {
    let device = state.app.unlock_local_device_platform_user().await.unwrap();
    device.lock();
}

#[tokio::test]
async fn without_a_password_the_app_has_no_lock() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let before = state.app_lock_status().unwrap();
    assert!(!before.password_set && !before.locked && !before.keys_sealed);

    state.create_account().await.unwrap();
    let status = state.app_lock_status().unwrap();
    assert!(!status.password_set && !status.locked && !status.keys_sealed);
    assert_eq!(status.retry_at_ms, None);
    assert!(!state.app_password_keys_sealed());
    assert_refused(state.app_lock(), AppLockErrorKind::NotSet);
    assert_refused(
        state.app_unlock("no password".to_owned()).await,
        AppLockErrorKind::NotSet,
    );
    assert_refused(
        state.app_password_remove("no password".to_owned()).await,
        AppLockErrorKind::NotSet,
    );
    // The OS keystore opens the device keys as it always did.
    assert_device_opens(&state).await;
    assert_eq!(
        serde_json::to_value(status).unwrap(),
        serde_json::json!({
            "passwordSet": false,
            "locked": false,
            "keysSealed": false,
            "retryAtMs": null,
            "seq": status.seq,
        })
    );
}

#[tokio::test]
async fn a_start_with_the_password_set_stays_offline_until_unlocked() {
    let directory = tempfile::tempdir().unwrap();
    {
        let config = Some(DesktopNetworkConfig::local());
        let state = DesktopState::open_with_network(Some(directory.path()), config).unwrap();
        state
            .create_account_with_password(Some("start password".to_owned()))
            .await
            .unwrap();
        let created = state.app_lock_status().unwrap();
        // The new account starts unlocked, with its keys open.
        assert!(created.password_set && !created.locked && !created.keys_sealed);
        assert_device_opens(&state).await;
    }

    let config = Some(DesktopNetworkConfig::local());
    let state = DesktopState::open_with_network(Some(directory.path()), config).unwrap();
    assert!(matches!(
        *state.account.lock().unwrap(),
        StartupAccount::Ready(_)
    ));
    let sealed = state.app_lock_status().unwrap();
    assert!(sealed.password_set && sealed.locked && sealed.keys_sealed);
    state.start_network().await;
    assert_eq!(
        state.network_condition().status,
        NetworkStatus::WaitingForAccount
    );
    assert!(!state.network.lock().await.is_running());
    let refused = state.app.unlock_local_device_platform_user().await;
    assert_refused(
        refused.map_err(map_device_unlock_error),
        AppLockErrorKind::Locked,
    );

    let wrong = state.app_unlock("not the password".to_owned()).await;
    let Err(DesktopStateError::AppLock(AppLockErrorKind::Wrong { retry_at_ms })) = wrong else {
        panic!("a wrong password must be refused as wrong: {wrong:?}");
    };
    let status = state.app_lock_status().unwrap();
    assert_eq!(status.retry_at_ms, Some(retry_at_ms));
    // The backoff counts from the entry's start, and one Argon2id derivation
    // in a debug build can outlast its first step, so an entry right after
    // is not reliably inside it here; hub-app's backoff test drives the
    // clock. What reaches the UI is the refusal's shape.
    let throttled = DesktopStateError::AppLock(AppLockErrorKind::Throttled { retry_at_ms });
    assert_eq!(
        serde_json::to_value(CommandError::from(throttled)).unwrap(),
        serde_json::json!({ "code": "app_password_throttled", "retryAtMs": retry_at_ms })
    );
    assert!(!state.network.lock().await.is_running());

    let wait = retry_at_ms.saturating_sub(now_ms().unwrap()) + 20;
    tokio::time::sleep(Duration::from_millis(wait)).await;
    let AppUnlock::Unlocked {
        status: unlocked,
        keys_opened,
    } = state.app_unlock("start password".to_owned()).await.unwrap()
    else {
        panic!("the app password must unlock");
    };
    assert!(keys_opened);
    assert!(unlocked.password_set && !unlocked.locked && !unlocked.keys_sealed);
    assert_eq!(unlocked.retry_at_ms, None);
    assert!(unlocked.seq > sealed.seq);
    state.start_network().await;
    assert_eq!(state.network_condition().status, NetworkStatus::Ready);
    assert!(state.network.lock().await.is_running());
    state.shutdown_network().await;
}

/// Finding 4: an unlock with a password opens the root for the mailbox pass
/// and closes it again; the network that starts after a first unlock runs the
/// pass, a later unlock runs it while the network already runs.
#[tokio::test]
async fn a_password_unlock_runs_the_mailbox_resume_and_closes_the_root() {
    let directory = tempfile::tempdir().unwrap();
    {
        let config = Some(DesktopNetworkConfig::local());
        let state = DesktopState::open_with_network(Some(directory.path()), config).unwrap();
        state
            .create_account_with_password(Some("unlock password".to_owned()))
            .await
            .unwrap();
    }
    let config = Some(DesktopNetworkConfig::local());
    let state = DesktopState::open_with_network(Some(directory.path()), config).unwrap();
    state.start_network().await;
    let identity = state.app.store().local_identity().unwrap().unwrap();

    let AppUnlock::Unlocked { keys_opened, .. } = state
        .app_unlock("unlock password".to_owned())
        .await
        .unwrap()
    else {
        panic!("the app password must unlock");
    };
    assert!(keys_opened);
    state.start_network().await;
    assert_eq!(
        state.network.lock().await.mailbox_resume_runs(),
        1,
        "the start runs the mailbox resume the unlock's root made possible"
    );
    assert!(
        !state.app.app_password_root_is_open(identity.account_id()),
        "the unlock's root closes when the resume ends"
    );

    state.app_lock().unwrap();
    let AppUnlock::Unlocked { keys_opened, .. } = state
        .app_unlock("unlock password".to_owned())
        .await
        .unwrap()
    else {
        panic!("the app password must unlock");
    };
    assert!(!keys_opened);
    assert_eq!(
        state.network.lock().await.mailbox_resume_runs(),
        2,
        "a later unlock runs the resume while the network is already up"
    );
    assert!(!state.app.app_password_root_is_open(identity.account_id()));
    state.shutdown_network().await;
}

/// Finding 8: a restore or approval ending releases only its own hold; the
/// root a shown pairing code opened stays for the later claim.
#[tokio::test]
async fn a_restore_close_keeps_the_root_a_shown_pairing_code_holds() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state
        .create_account_with_password(Some("root password".to_owned()))
        .await
        .unwrap();
    let identity = state.app.store().local_identity().unwrap().unwrap();
    let shown_code = state
        .open_root_for_action(Some("root password".to_owned()))
        .await
        .unwrap();
    let restore = state
        .open_root_for_action(Some("root password".to_owned()))
        .await
        .unwrap();
    assert!(shown_code && restore);
    state.close_root_action();
    assert!(
        state.app.app_password_root_is_open(identity.account_id()),
        "the restore's close keeps the shown code's root"
    );
    state.close_root_action();
    assert!(
        !state.app.app_password_root_is_open(identity.account_id()),
        "the last holder closes it"
    );
}

#[tokio::test]
async fn a_lock_keeps_the_keys_open_and_the_password_changes_wait_for_the_unlock() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state
        .create_account_with_password(Some("lock password".to_owned()))
        .await
        .unwrap();

    let locked = state.app_lock().unwrap();
    assert!(locked.locked && !locked.keys_sealed);
    // A call, a transfer or sync running behind the lock keeps signing.
    assert_device_opens(&state).await;
    let current = Some("lock password".to_owned());
    assert_refused(
        state
            .app_password_set(current.clone(), "next password".to_owned())
            .await,
        AppLockErrorKind::Locked,
    );
    assert_refused(
        state.app_password_remove("lock password".to_owned()).await,
        AppLockErrorKind::Locked,
    );
    // A second lock is no error: the app stays locked.
    assert!(state.app_lock().unwrap().locked);

    let AppUnlock::Unlocked {
        status: unlocked,
        keys_opened,
    } = state.app_unlock("lock password".to_owned()).await.unwrap()
    else {
        panic!("the app password must unlock");
    };
    assert!(!unlocked.locked && !keys_opened);
    assert_refused(
        state
            .app_password_set(None, "next password".to_owned())
            .await,
        AppLockErrorKind::CurrentRequired,
    );
    let changed = state
        .app_password_set(current, "next password".to_owned())
        .await
        .unwrap();
    assert!(changed.password_set && !changed.locked);
    let removed = state
        .app_password_remove("next password".to_owned())
        .await
        .unwrap();
    assert!(!removed.password_set && !removed.locked);
    assert_refused(state.app_lock(), AppLockErrorKind::NotSet);
    assert_device_opens(&state).await;
}

/// IPC-01: Ctrl+L or the idle timer locks while a password is being set or
/// changed. The change finishing afterwards never opens the app: its status is
/// newer than the lock's and still locked, and the new password unlocks.
#[tokio::test]
async fn a_lock_made_during_a_password_change_outlives_the_change() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();

    for (current, next) in [
        (None, "first password"),
        (Some("first password"), "second password"),
    ] {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let change =
            state.app_password_set_gated(current.map(str::to_owned), next.to_owned(), async move {
                entered_tx.send(()).unwrap();
                release_rx.await.unwrap();
            });
        let lock = async {
            entered_rx.await.unwrap();
            let locked = state.app_lock().unwrap();
            release_tx.send(()).unwrap();
            locked
        };
        let (changed, locked) = tokio::join!(change, lock);
        let changed = changed.unwrap();
        assert!(locked.locked);
        // The UI takes the higher `seq`: the change's status, which must stay locked.
        assert!(changed.seq > locked.seq);
        assert!(changed.password_set && changed.locked, "{changed:?}");
        assert!(state.app_lock_status().unwrap().locked);
        assert_refused(state.require_app_unlocked(), AppLockErrorKind::Locked);

        let AppUnlock::Unlocked {
            status: unlocked,
            keys_opened,
        } = state.app_unlock(next.to_owned()).await.unwrap()
        else {
            panic!("the new app password must unlock");
        };
        assert!(!unlocked.locked && !keys_opened);
        assert!(unlocked.seq > changed.seq);
    }

    // Without a lock meanwhile, a change leaves the app unlocked.
    let changed = state
        .app_password_set(
            Some("second password".to_owned()),
            "third password".to_owned(),
        )
        .await
        .unwrap();
    assert!(changed.password_set && !changed.locked);
}

#[tokio::test]
async fn a_refused_password_input_creates_no_account() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    assert_refused(
        state
            .create_account_with_password(Some(String::new()))
            .await,
        AppLockErrorKind::PasswordEmpty,
    );
    let too_long = "x".repeat(MAX_APP_PASSWORD_BYTES + 1);
    assert_refused(
        state.create_account_with_password(Some(too_long)).await,
        AppLockErrorKind::PasswordTooLong,
    );
    assert!(matches!(
        *state.account.lock().unwrap(),
        StartupAccount::Uninitialized
    ));
    assert_refused(
        state.app_unlock("any".to_owned()).await,
        AppLockErrorKind::NoAccount,
    );
}

#[test]
fn activity_persistence_refusal_has_its_own_code_without_password_backoff() {
    let error = map_app_password_error(AppPasswordError::ActivityNotSaved);
    let value = serde_json::to_value(CommandError::from(error)).unwrap();
    assert_eq!(value["code"], "app_password_activity_not_saved");
    assert!(value["retryAtMs"].is_null());
}

#[test]
fn authenticated_unreadable_payload_is_not_a_password_failure() {
    let error = map_app_password_error(AppPasswordError::Vault(
        hub_crypto::VaultError::InvalidPayload,
    ));
    assert_refused::<()>(Err(error), AppLockErrorKind::UnreadablePayload);
    assert_eq!(AppLockErrorKind::UnreadablePayload.code(), "store_corrupt");
    assert_eq!(AppLockErrorKind::UnreadablePayload.retry_at_ms(), None);
}

#[tokio::test]
async fn a_password_account_opens_its_root_for_backups_with_the_app_password() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state
        .create_account_with_password(Some("root password".to_owned()))
        .await
        .unwrap();
    let identity = state.app.store().local_identity().unwrap().unwrap();
    // Onboarding seals both vaults with the password, so a backup's root opens
    // after the app password checks out.
    let root = state
        .unlock_backup_root(
            identity,
            Some(zeroize::Zeroizing::new("root password".to_owned())),
        )
        .await
        .unwrap();
    assert_eq!(root.root().account_id(), identity.account_id());
    root.lock();
    let wrong = state
        .unlock_backup_root(
            identity,
            Some(zeroize::Zeroizing::new("wrong password".to_owned())),
        )
        .await;
    assert!(matches!(wrong, Err(error) if error.code == "account_export_waiting_unlock"));
}
