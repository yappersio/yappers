//! DF-W02: a successful unlock moves the inactivity wipe's deadline, even when writing the
//! new activity fails for a moment. Real HubApp authentication and settings APIs with
//! disposable Windows DPAPI vault files; no network, OS clock change, UI or wipe call.
#![cfg(windows)]

use hub_app::{AppPasswordEntry, DeadhandRecoveryProof, HubApp, InitialVaultProtector};
use hub_crypto::VaultPassword;

const T0: u64 = 1_800_000_000_000;
const DAY_MS: u64 = 86_400_000;
const UNLOCK_AT: u64 = T0 + 5 * DAY_MS / 2;
const RELOCK_AT: u64 = UNLOCK_AT + 60_000;
const PASSWORD: &str = "disposable deadhand password";

fn block_activity_staging(directory: &std::path::Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(directory.join("deadhand.activity.tmp"))
        .unwrap()
}

async fn configured_account() -> (tempfile::TempDir, HubApp) {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    // WindowsUser seals bytes using DPAPI; no named keychain credential is
    // installed. Both vaults and every fault-injection path are in this tempdir.
    let created = app
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    assert!(created.is_ready());
    let words: Vec<&str> = created
        .account()
        .backup_words()
        .expect("new Windows account exposes its recovery words")
        .split_whitespace()
        .collect();
    app.set_app_password(None, VaultPassword::new(PASSWORD), T0)
        .await
        .unwrap();
    let settings = app
        .set_deadhand_inactivity(
            VaultPassword::new(PASSWORD),
            Some(3),
            Some(DeadhandRecoveryProof::Words([
                (0, words[0]),
                (1, words[1]),
                (2, words[2]),
            ])),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(settings.inactivity_days(), Some(3));
    assert_eq!(settings.last_unlocked_ms(), Some(T0));
    drop(created);
    // Start with sealed keys exactly as a fresh process would.
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    (directory, app)
}

#[tokio::test]
async fn a_saved_relock_moves_the_wipe_deadline_positive_control() {
    let (directory, app) = configured_account().await;
    assert!(matches!(
        app.unlock_app_password(VaultPassword::new(PASSWORD), UNLOCK_AT)
            .await
            .unwrap(),
        AppPasswordEntry::Unlocked
    ));
    // This is the public core call used by DesktopState::app_lock. The native
    // UI lock method is private; this test does not claim to drive that UI.
    app.record_deadhand_presence(RELOCK_AT).unwrap();
    assert_eq!(
        app.deadhand_settings().unwrap().last_unlocked_ms(),
        Some(RELOCK_AT)
    );
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(!app.deadhand_inactivity_due(T0 + 3 * DAY_MS));
    assert!(!app.deadhand_inactivity_due(T0 + 4 * DAY_MS));
    // The real implementation still arms at the renewed period; no deletion is performed by
    // this predicate. Its grace passes on the monotonic clock within one run (CLK-A7), so the
    // wipe comes at a later start, a grace on the wall clock past the last check of that run.
    assert!(!app.deadhand_inactivity_due(RELOCK_AT + 3 * DAY_MS));
    assert!(!app.deadhand_inactivity_due(RELOCK_AT + 4 * DAY_MS));
    assert!(!directory.path().join("deadhand.wipe").exists());
    drop(app);
    assert_eq!(
        hub_app::deadhand_start(directory.path(), RELOCK_AT + 5 * DAY_MS, &[], None)
            .await
            .unwrap(),
        hub_app::DeadhandStart::InactivityWipe
    );
}

#[tokio::test]
async fn an_unlock_whose_activity_write_failed_does_not_make_the_wipe_due_early() {
    let (directory, app) = configured_account().await;
    // Isolate only deadhand's staging write: File::create cannot open a
    // directory as a file. Vaults, store, settings reads and auth writes are
    // untouched. Removing this empty directory ends the injected I/O fault.
    let staging = directory.path().join("deadhand.bin.tmp");
    std::fs::create_dir(&staging).unwrap();
    assert!(matches!(
        app.unlock_app_password(VaultPassword::new(PASSWORD), UNLOCK_AT)
            .await
            .unwrap(),
        AppPasswordEntry::Unlocked
    ));
    // Include an unlocked-owner retry while the same short-lived fault is
    // still present. The independent activity record makes these writes durable.
    assert!(app.record_deadhand_presence(UNLOCK_AT + 30_000).is_ok());
    // Relocking uses the same public core call; it too sees the write fault.
    assert!(app.record_deadhand_presence(RELOCK_AT).is_ok());
    std::fs::remove_dir(&staging).unwrap();
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    let saved = app.deadhand_settings().unwrap().last_unlocked_ms();
    assert!(!app.deadhand_inactivity_due(T0 + 3 * DAY_MS));
    let prematurely_due = app.deadhand_inactivity_due(T0 + 4 * DAY_MS);
    assert!(!directory.path().join("deadhand.wipe").exists());
    eprintln!(
        "saved_activity={saved:?}, accepted_unlock={UNLOCK_AT}, \
         checked_at={}, prematurely_due={prematurely_due}",
        T0 + 4 * DAY_MS
    );
    assert!(
        !prematurely_due,
        "successful unlock was forgotten: wipe became due only 1.5 days \
         after authentication despite a configured three-day period"
    );
}

#[tokio::test]
async fn an_acknowledged_unlock_survives_crash_without_a_status_read_or_retry() {
    let (directory, app) = configured_account().await;
    let staging = directory.path().join("deadhand.bin.tmp");
    std::fs::create_dir(&staging).unwrap();
    assert!(matches!(
        app.unlock_app_password(VaultPassword::new(PASSWORD), UNLOCK_AT)
            .await
            .unwrap(),
        AppPasswordEntry::Unlocked
    ));
    // No relock, status read, due check, quit hook or destructor flush before loss of RAM.
    drop(app);
    for now in [T0 + 3 * DAY_MS, T0 + 4 * DAY_MS] {
        assert_eq!(
            hub_app::deadhand_start(directory.path(), now, &[], None)
                .await
                .unwrap(),
            hub_app::DeadhandStart::Continue
        );
    }
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(!app.deadhand_inactivity_due(T0 + 4 * DAY_MS));
    std::fs::remove_dir(&staging).unwrap();
    assert!(!app.deadhand_inactivity_due(UNLOCK_AT + 3 * DAY_MS));
    // Armed; the grace passes at a later start (CLK-A7: never on a wall jump within a run).
    drop(app);
    assert_eq!(
        hub_app::deadhand_start(directory.path(), UNLOCK_AT + 4 * DAY_MS, &[], None)
            .await
            .unwrap(),
        hub_app::DeadhandStart::InactivityWipe
    );
}

#[tokio::test]
async fn unlock_is_not_acknowledged_when_neither_activity_path_can_be_written() {
    let (directory, app) = configured_account().await;
    std::fs::create_dir(directory.path().join("deadhand.bin.tmp")).unwrap();
    let _activity_guard = block_activity_staging(directory.path());
    assert!(matches!(
        app.unlock_app_password(VaultPassword::new(PASSWORD), UNLOCK_AT)
            .await,
        Err(hub_app::AppPasswordError::ActivityNotSaved)
    ));
    assert!(app.app_password_status().unwrap().keys_sealed());
}

#[tokio::test]
async fn a_failed_activity_save_does_not_commit_a_new_password() {
    let (directory, app) = configured_account().await;
    let settings_stage = directory.path().join("deadhand.bin.tmp");
    let activity_stage = directory.path().join("deadhand.activity.tmp");
    std::fs::create_dir(&settings_stage).unwrap();
    let activity_guard = block_activity_staging(directory.path());
    assert!(matches!(
        app.set_app_password(
            Some(VaultPassword::new(PASSWORD)),
            VaultPassword::new("a replacement password"),
            UNLOCK_AT
        )
        .await,
        Err(hub_app::AppPasswordError::ActivityNotSaved)
    ));
    drop(app);
    std::fs::remove_dir(settings_stage).unwrap();
    drop(activity_guard);
    std::fs::remove_file(activity_stage).unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(matches!(
        app.unlock_app_password(VaultPassword::new(PASSWORD), UNLOCK_AT + 1_000)
            .await
            .unwrap(),
        AppPasswordEntry::Unlocked
    ));
}

#[tokio::test]
async fn corrupt_deadhand_settings_cannot_permanently_block_unlock() {
    let (directory, app) = configured_account().await;
    std::fs::write(
        directory.path().join("deadhand.bin"),
        b"foreign or torn settings",
    )
    .unwrap();
    assert!(matches!(
        app.unlock_app_password(VaultPassword::new(PASSWORD), UNLOCK_AT)
            .await
            .unwrap(),
        AppPasswordEntry::Unlocked
    ));
    assert!(!app.deadhand_inactivity_due(T0 + 100 * DAY_MS));
    assert!(!app.deadhand_inactivity_due(T0 + 101 * DAY_MS));
    assert!(!directory.path().join("deadhand.armed").exists());
}

#[tokio::test]
async fn corrupt_activity_is_repaired_by_unlock_without_reading_it_first() {
    let (directory, app) = configured_account().await;
    std::fs::create_dir(directory.path().join("deadhand.bin.tmp")).unwrap();
    std::fs::write(
        directory.path().join("deadhand.activity"),
        b"foreign or torn activity",
    )
    .unwrap();
    assert!(matches!(
        app.unlock_app_password(VaultPassword::new(PASSWORD), UNLOCK_AT)
            .await
            .unwrap(),
        AppPasswordEntry::Unlocked
    ));
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        app.deadhand_settings().unwrap().last_unlocked_ms(),
        Some(UNLOCK_AT)
    );
    assert!(!app.deadhand_inactivity_due(T0 + 4 * DAY_MS));
    assert!(!directory.path().join("deadhand.armed").exists());
}

#[tokio::test]
async fn unreadable_settings_still_save_activity_and_allow_unlock() {
    let (directory, app) = configured_account().await;
    let settings = directory.path().join("deadhand.bin");
    let saved = std::fs::read(&settings).unwrap();
    std::fs::remove_file(&settings).unwrap();
    std::fs::create_dir(&settings).unwrap();
    assert!(matches!(
        app.unlock_app_password(VaultPassword::new(PASSWORD), UNLOCK_AT)
            .await
            .unwrap(),
        AppPasswordEntry::Unlocked
    ));
    drop(app);
    std::fs::remove_dir(&settings).unwrap();
    std::fs::write(&settings, saved).unwrap();
    assert_eq!(
        hub_app::deadhand_start(directory.path(), T0 + 4 * DAY_MS, &[], None)
            .await
            .unwrap(),
        hub_app::DeadhandStart::Continue
    );
    assert!(!directory.path().join("deadhand.armed").exists());
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        app.deadhand_settings().unwrap().last_unlocked_ms(),
        Some(UNLOCK_AT)
    );
}

#[tokio::test]
async fn an_unreadable_activity_record_does_not_block_a_writable_replacement() {
    use std::os::windows::fs::OpenOptionsExt;
    let (directory, app) = configured_account().await;
    std::fs::create_dir(directory.path().join("deadhand.bin.tmp")).unwrap();
    let activity = directory.path().join("deadhand.activity");
    std::fs::write(&activity, b"unreadable activity").unwrap();
    // Allow writes and replacement, but refuse reads of the old file.
    let guard = std::fs::OpenOptions::new()
        .write(true)
        .share_mode(0x2 | 0x4)
        .open(&activity)
        .unwrap();
    assert!(std::fs::read(&activity).is_err());
    assert!(matches!(
        app.unlock_app_password(VaultPassword::new(PASSWORD), UNLOCK_AT)
            .await
            .unwrap(),
        AppPasswordEntry::Unlocked
    ));
    drop(guard);
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        app.deadhand_settings().unwrap().last_unlocked_ms(),
        Some(UNLOCK_AT)
    );
}
