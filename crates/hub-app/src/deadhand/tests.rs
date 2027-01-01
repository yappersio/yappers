use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use hub_core::ids::{AccountId, DeviceId, ManifestId};
use hub_crypto::VaultPassword;

use super::*;
use crate::{AccountDevice, AppPasswordEntry, InitialVaultProtector};

const T0: u64 = 1_800_000_000_000;

fn password(value: &str) -> VaultPassword {
    VaultPassword::new(value)
}

/// An account whose vaults the sync initializer sealed with `value`,
/// reopened as a fresh process would see it.
fn password_account(directory: &Path, value: &str) -> HubApp {
    {
        let app = HubApp::open(Some(directory)).unwrap();
        app.create_account(InitialVaultProtector::Password(&password(value)))
            .unwrap();
    }
    HubApp::open(Some(directory)).unwrap()
}

fn verifier(value: &str) -> PasswordVerifier {
    PasswordVerifier::derive(&password(value), &mut OsEntropy).unwrap()
}

/// Writes settings as a change through the proofs would have left them.
fn store(directory: &Path, stored: StoredDeadhand) {
    store_settings(directory, &stored).unwrap();
}

#[tokio::test]
async fn daily_use_of_another_account_keeps_a_closed_account_across_starts() {
    for active in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        drop(password_account(path, "app password"));
        store(
            path,
            StoredDeadhand {
                inactivity_days: Some(3),
                last_unlocked_ms: T0,
                ..StoredDeadhand::default()
            },
        );
        for day in 1..=6 {
            let now = T0 + day * DAY_MS;
            if active {
                DeadhandSettings::record_closed_slot_presence(path, now).unwrap();
            }
            let result = deadhand_start(path, now, &[], None).await.unwrap();
            if !active && day >= 4 && matches!(&result, DeadhandStart::InactivityWipe) {
                break;
            }
            assert_eq!(result, DeadhandStart::Continue);
            assert!(active || day < 6);
        }
    }
}

#[test]
fn closed_presence_skips_disabled_and_marked_accounts() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    DeadhandSettings::record_closed_slot_presence(path, T0).unwrap();
    assert!(entries(path).is_empty());
    let stored = StoredDeadhand {
        inactivity_days: Some(3),
        last_unlocked_ms: T0,
        ..StoredDeadhand::default()
    };
    store(path, stored);
    write_wipe_incomplete(path).unwrap();
    DeadhandSettings::record_closed_slot_presence(path, T0 + DAY_MS).unwrap();
    assert_eq!(load_settings(path).unwrap().last_unlocked_ms, T0);
    clear_wipe_incomplete(path).unwrap();
    write_wipe_marker(path).unwrap();
    DeadhandSettings::record_closed_slot_presence(path, T0 + DAY_MS).unwrap();
    assert_eq!(load_settings(path).unwrap().last_unlocked_ms, T0);
    assert!(wipe_pending(path));
}

fn entries(directory: &Path) -> Vec<String> {
    let mut names = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    names.sort();
    names
}

/// The folders a staging put inside `data_dir`; their names carry a stamp.
fn staged_profiles(directory: &Path) -> Vec<PathBuf> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(STAGED_WEBVIEW_PROFILE))
        })
        .collect()
}

#[test]
fn the_settings_file_round_trips_and_refuses_torn_or_foreign_bytes() {
    let stored = StoredDeadhand {
        panic_shortcut: Some("Control+Alt+KeyP".to_owned()),
        duress: Some(verifier("duress")),
        inactivity_days: Some(14),
        last_unlocked_ms: T0,
    };
    let encoded = stored.encode().unwrap();
    assert!(encoded.len() <= MAX_SETTINGS_BYTES);
    let decoded = StoredDeadhand::decode(&encoded).unwrap();
    assert_eq!(decoded.view(), stored.view());
    assert_eq!(decoded.duress, stored.duress);
    assert_eq!(
        decoded.view().wipe_due_at_ms(),
        Some(T0 + 14 * DAY_MS + WIPE_GRACE_MS)
    );
    let off = StoredDeadhand::default();
    assert_eq!(
        StoredDeadhand::decode(&off.encode().unwrap())
            .unwrap()
            .view(),
        DeadhandSettings::default()
    );

    let mut foreign = encoded.clone();
    foreign[0] ^= 1;
    let mut trailing = encoded.clone();
    trailing.push(0);
    let mut unknown_flag = encoded.clone();
    unknown_flag[SETTINGS_MAGIC.len() + 2] |= 8;
    let mut unoffered_period = encoded.clone();
    unoffered_period[SETTINGS_MAGIC.len() + 3] = 5;
    let mut flag_without_shortcut = off.encode().unwrap();
    flag_without_shortcut[SETTINGS_MAGIC.len() + 2] = FLAG_PANIC;
    for torn in [
        foreign,
        trailing,
        unknown_flag,
        unoffered_period,
        flag_without_shortcut,
        encoded[..encoded.len() - 1].to_vec(),
        Vec::new(),
    ] {
        assert!(matches!(
            StoredDeadhand::decode(&torn),
            Err(DeadhandError::Corrupt)
        ));
    }
}

/// FC-12: a newer settings or activity layout is good data from a newer app. It must never read
/// as "all triggers off" and must never silently disarm the inactivity wipe.
#[tokio::test]
async fn a_future_deadhand_version_never_disarms() {
    let directory = tempfile::tempdir().unwrap();
    let stored = StoredDeadhand {
        panic_shortcut: None,
        duress: None,
        inactivity_days: Some(3),
        last_unlocked_ms: T0,
    };
    let mut future = stored.encode().unwrap();
    future[SETTINGS_MAGIC.len()..SETTINGS_MAGIC.len() + 2]
        .copy_from_slice(&(SETTINGS_VERSION + 1).to_be_bytes());
    fs::write(directory.path().join(SETTINGS_FILE), &future).unwrap();

    assert!(matches!(
        load_settings_file(directory.path()),
        Err(DeadhandError::NeedsNewerApp(_))
    ));
    assert!(
        matches!(
            settings_for_edit(directory.path()),
            Err(DeadhandError::NeedsNewerApp(_))
        ),
        "the settings screen must not show every trigger off"
    );
    let start = deadhand_start(directory.path(), T0, &[], None).await;
    assert!(
        matches!(start, Err(DeadhandError::NeedsNewerApp(_))),
        "startup must ask for an update instead of continuing disarmed"
    );
    assert_eq!(
        fs::read(directory.path().join(SETTINGS_FILE)).unwrap(),
        future,
        "a newer file is never rewritten"
    );

    let mut activity = [0_u8; 18];
    activity[..8].copy_from_slice(ACTIVITY_MAGIC);
    activity[8..10].copy_from_slice(&(ACTIVITY_VERSION + 1).to_be_bytes());
    activity[10..].copy_from_slice(&T0.to_be_bytes());
    fs::write(directory.path().join(ACTIVITY_FILE), activity).unwrap();
    assert!(matches!(
        load_activity(directory.path()),
        Err(DeadhandError::NeedsNewerApp(_))
    ));
}

#[tokio::test]
async fn the_duress_password_answers_duress_and_opens_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "app password");
    store(
        directory.path(),
        StoredDeadhand {
            duress: Some(verifier("duress password")),
            ..StoredDeadhand::default()
        },
    );

    assert_eq!(
        app.unlock_app_password(password("duress password"), T0)
            .await
            .unwrap(),
        AppPasswordEntry::Duress
    );
    assert!(app.app_password_status().unwrap().keys_sealed());
    assert!(matches!(
        app.unlock_app_password(password("neither"), T0 + 600_000)
            .await,
        Err(AppPasswordError::Wrong { .. })
    ));
    assert_eq!(
        app.unlock_app_password(password("app password"), T0 + 1_200_000)
            .await
            .unwrap(),
        AppPasswordEntry::Unlocked
    );
    assert!(!app.app_password_status().unwrap().keys_sealed());
}

/// H1: the duress password never opens the cached root a correct unlock
/// holds; it stays a wrong password there.
#[tokio::test]
async fn a_cached_root_never_takes_the_duress_password() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "app password");
    store(
        directory.path(),
        StoredDeadhand {
            duress: Some(verifier("duress password")),
            ..StoredDeadhand::default()
        },
    );
    app.unlock_app_password(password("app password"), T0)
        .await
        .unwrap();
    assert!(matches!(
        app.unlock_local_root_with_password(password("duress password"), T0 + 1)
            .await,
        Err(crate::LocalRootUnlockError::AppPassword(
            AppPasswordError::Wrong { .. }
        ))
    ));
}

#[tokio::test]
async fn a_duress_entry_takes_as_long_as_a_real_or_a_wrong_one() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "app password");
    store(
        directory.path(),
        StoredDeadhand {
            duress: Some(verifier("duress password")),
            ..StoredDeadhand::default()
        },
    );

    // Each entry lands after the previous one's backoff (at most 5 min).
    let mut now_ms = T0;
    let mut fastest = [f64::MAX; 3];
    for _ in 0..3 {
        for (slot, value) in ["app password", "duress password", "wrong password"]
            .into_iter()
            .enumerate()
        {
            now_ms += 600_000;
            let started = Instant::now();
            let _ = app.unlock_app_password(password(value), now_ms).await;
            fastest[slot] = fastest[slot].min(started.elapsed().as_secs_f64());
        }
    }
    // One derivation short would halve an entry: the bounds leave room for a
    // loaded machine and none for that.
    let [real, duress, wrong] = fastest;
    for other in [duress, wrong] {
        let ratio = other / real;
        assert!(
            (0.6..1.67).contains(&ratio),
            "real {real:.3}s, duress {duress:.3}s, wrong {wrong:.3}s"
        );
    }
}

#[tokio::test]
async fn a_duress_entry_waits_out_the_backoff_like_any_other() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "app password");
    store(
        directory.path(),
        StoredDeadhand {
            duress: Some(verifier("duress password")),
            ..StoredDeadhand::default()
        },
    );
    assert!(matches!(
        app.unlock_app_password(password("wrong"), T0).await,
        Err(AppPasswordError::Wrong { retry_at_ms }) if retry_at_ms == T0 + 250
    ));
    assert!(matches!(
        app.unlock_app_password(password("duress password"), T0 + 100)
            .await,
        Err(AppPasswordError::Throttled { retry_at_ms }) if retry_at_ms == T0 + 250
    ));
    // A duress entry counts as a failed one toward the next backoff.
    assert_eq!(
        app.unlock_app_password(password("duress password"), T0 + 250)
            .await
            .unwrap(),
        AppPasswordEntry::Duress
    );
    // Read at the entries' own clock: the status reads the real one, which stands before T0.
    assert!(matches!(
        app.unlock_app_password(password("app password"), T0 + 260)
            .await,
        Err(AppPasswordError::Throttled { retry_at_ms }) if retry_at_ms == T0 + 750
    ));
}

#[tokio::test]
async fn a_password_change_or_removal_takes_the_duress_password_for_a_wrong_one() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "app password");
    store(
        directory.path(),
        StoredDeadhand {
            duress: Some(verifier("duress password")),
            ..StoredDeadhand::default()
        },
    );
    assert!(matches!(
        app.set_app_password(
            Some(password("duress password")),
            password("next password"),
            T0,
        )
        .await,
        Err(AppPasswordError::Wrong { .. })
    ));
    assert!(matches!(
        app.remove_app_password(password("duress password"), T0 + 600_000)
            .await,
        Err(AppPasswordError::Wrong { .. })
    ));
    assert!(app.deadhand_settings().unwrap().duress_set());
}

#[tokio::test]
async fn the_app_and_duress_passwords_must_differ_both_ways() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "app password");
    assert!(matches!(
        app.set_deadhand_duress(
            password("app password"),
            Some(password("app password")),
            Some(DeadhandRecoveryProof::OtherDevice),
            T0,
        )
        .await,
        Err(DeadhandError::DuressSameAsPassword)
    ));
    assert!(!app.deadhand_settings().unwrap().duress_set());

    store(
        directory.path(),
        StoredDeadhand {
            duress: Some(verifier("duress password")),
            ..StoredDeadhand::default()
        },
    );
    assert!(matches!(
        app.set_app_password(
            Some(password("app password")),
            password("duress password"),
            T0 + 600_000,
        )
        .await,
        Err(AppPasswordError::SameAsDuress)
    ));
    assert_eq!(
        app.unlock_app_password(password("app password"), T0 + 1_200_000)
            .await
            .unwrap(),
        AppPasswordEntry::Unlocked
    );
}

#[tokio::test]
async fn turning_a_trigger_on_needs_the_password_and_a_recovery_proof() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "app password");
    assert!(matches!(
        app.set_deadhand_inactivity(password("app password"), Some(5), None, T0)
            .await,
        Err(DeadhandError::PeriodInvalid)
    ));
    assert!(matches!(
        app.set_deadhand_panic(password("app password"), Some(String::new()), None, T0)
            .await,
        Err(DeadhandError::ShortcutInvalid)
    ));
    assert!(matches!(
        app.set_deadhand_inactivity(password("app password"), Some(7), None, T0)
            .await,
        Err(DeadhandError::RecoveryProofRequired)
    ));
    // A single device: another device cannot prove the account outlives the
    // wipe, and the words proof opens the password-sealed root with the same
    // password and reads the wrong words.
    assert!(matches!(
        app.set_deadhand_inactivity(
            password("app password"),
            Some(7),
            Some(DeadhandRecoveryProof::OtherDevice),
            T0,
        )
        .await,
        Err(DeadhandError::NoOtherDevice)
    ));
    let words = [(0, "abandon"), (1, "abandon"), (2, "abandon")];
    assert!(matches!(
        app.set_deadhand_inactivity(
            password("app password"),
            Some(7),
            Some(DeadhandRecoveryProof::Words(words)),
            T0,
        )
        .await,
        Err(DeadhandError::RecoveryWordsWrong)
    ));
    assert!(matches!(
        app.set_deadhand_inactivity(
            password("wrong password"),
            Some(7),
            Some(DeadhandRecoveryProof::OtherDevice),
            T0,
        )
        .await,
        Err(DeadhandError::Password(AppPasswordError::Wrong { .. }))
    ));
    assert_eq!(
        app.deadhand_settings().unwrap(),
        DeadhandSettings::default()
    );

    // Changing or turning off a trigger that is on needs no proof.
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(7),
            last_unlocked_ms: T0,
            ..StoredDeadhand::default()
        },
    );
    let changed = app
        .set_deadhand_inactivity(password("app password"), Some(30), None, T0 + 600_000)
        .await
        .unwrap();
    assert_eq!(changed.inactivity_days(), Some(30));
    assert_eq!(
        changed.wipe_due_at_ms(),
        Some(T0 + 600_000 + 30 * DAY_MS + WIPE_GRACE_MS)
    );
    let off = app
        .set_deadhand_inactivity(password("app password"), None, None, T0 + 1_200_000)
        .await
        .unwrap();
    assert_eq!(off, DeadhandSettings::default());
    assert!(!directory.path().join(SETTINGS_FILE).exists());
}

#[test]
fn another_active_device_proves_that_the_account_outlives_a_wipe() {
    let device = |seed: u8, status, is_local| AccountDevice {
        device_id: DeviceId::from_bytes([seed; 32]),
        device_generation: 1,
        status,
        is_local,
        iroh_endpoint_id: None,
    };
    let mut list = AccountDeviceList {
        account_id: AccountId::from_bytes([1; 32]),
        manifest_id: ManifestId::from_bytes([2; 32]),
        devices: vec![
            device(3, DeviceAuthorityStatus::Active, true),
            device(4, DeviceAuthorityStatus::Revoked, false),
            device(5, DeviceAuthorityStatus::Inactive, false),
        ],
    };
    assert!(!has_other_active_device(&list));
    list.devices
        .push(device(6, DeviceAuthorityStatus::Active, false));
    assert!(has_other_active_device(&list));
}

#[tokio::test]
async fn removing_the_app_password_turns_every_trigger_off_first() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "app password");
    store(
        directory.path(),
        StoredDeadhand {
            panic_shortcut: Some("Control+Alt+KeyP".to_owned()),
            duress: Some(verifier("duress password")),
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
        },
    );
    app.unlock_app_password(password("app password"), T0)
        .await
        .unwrap();
    app.remove_app_password(password("app password"), T0 + 1_000)
        .await
        .unwrap();
    assert_eq!(
        app.deadhand_settings().unwrap(),
        DeadhandSettings::default()
    );
    assert!(!directory.path().join(SETTINGS_FILE).exists());
}

#[tokio::test]
async fn the_panic_prompt_needs_the_trigger_on_and_a_right_password() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "app password");
    assert!(matches!(
        app.confirm_deadhand_wipe(password("app password"), T0)
            .await,
        Err(DeadhandError::PanicOff)
    ));
    store(
        directory.path(),
        StoredDeadhand {
            panic_shortcut: Some("Control+Alt+KeyP".to_owned()),
            duress: Some(verifier("duress password")),
            ..StoredDeadhand::default()
        },
    );
    assert!(matches!(
        app.confirm_deadhand_wipe(password("wrong password"), T0)
            .await,
        Err(DeadhandError::Password(AppPasswordError::Wrong { retry_at_ms }))
            if retry_at_ms == T0 + 250
    ));
    app.confirm_deadhand_wipe(password("app password"), T0 + 600_000)
        .await
        .unwrap();
    app.confirm_deadhand_wipe(password("duress password"), T0 + 1_200_000)
        .await
        .unwrap();
    // Confirming opens nothing: the keys stay sealed until an unlock.
    assert!(app.app_password_status().unwrap().keys_sealed());
}

#[tokio::test]
async fn a_begun_wipe_destroys_the_keys_at_once_and_the_next_start_finishes_it() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "app password");
    app.unlock_app_password(password("app password"), T0)
        .await
        .unwrap();
    fs::create_dir_all(directory.path().join("content-blobs")).unwrap();
    fs::write(
        directory.path().join("content-blobs").join("blob"),
        b"photo",
    )
    .unwrap();

    app.begin_deadhand_wipe().await.unwrap();
    assert!(!directory.path().join("vault").exists());
    assert!(directory.path().join(WIPE_MARKER_FILE).exists());
    // The vault the password opened is closed, and nothing opens another.
    assert!(app.unlock_local_device_windows().is_err());
    assert!(app.app_password_status().is_err());
    drop(app);

    assert_eq!(
        deadhand_start(directory.path(), T0, &[], None)
            .await
            .unwrap(),
        DeadhandStart::FinishedWipe
    );
    assert!(entries(directory.path()).is_empty());
    // The app starts at onboarding, as if newly installed.
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(app.store().local_identity().unwrap().is_none());
    assert!(matches!(
        app.app_password_status(),
        Err(AppPasswordError::AccountNotInitialized)
    ));
    drop(app);
    assert_eq!(
        deadhand_start(directory.path(), T0, &[], None)
            .await
            .unwrap(),
        DeadhandStart::Continue
    );
}

#[test]
fn only_our_own_moved_aside_names_are_recognized() {
    let name = std::ffi::OsStr::new("yappers");
    for accepted in [
        "yappers.moved-20261006-141320",
        "yappers.moved-20261006-141320-2",
        "yappers.moved-1791234567",
        "yappers.moved-1791234567-3",
    ] {
        assert!(is_moved_aside_name(name, accepted.as_ref()), "{accepted}");
    }
    for refused in [
        "yappers",
        "yappers.moved-",
        "yappers.moved-x",
        "yappers.moved-2026-",
        "yappers.moved-1-2-3-4",
        "yappers.moved-1/../x",
        "yappers2.moved-20261006-141320",
        "other.moved-20261006-141320",
        "yappers.moved-20261006-141320.bak",
        "Yappers.moved-1",
    ] {
        assert!(!is_moved_aside_name(name, refused.as_ref()), "{refused}");
    }
}

#[tokio::test]
async fn the_wipe_destroys_moved_aside_folders_and_nothing_else_beside_the_data_dir() {
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("yappers");
    // A Start fresh moved an account aside; its root vault still holds the recovery words.
    let moved = root.path().join("yappers.moved-20261006-141320-2");
    drop(password_account(&moved, "old password"));
    assert!(moved.join("vault").exists());
    let mobile_moved = root.path().join("yappers.moved-1791234567");
    fs::create_dir_all(&mobile_moved).unwrap();
    fs::write(mobile_moved.join("history"), b"plain").unwrap();
    // Not ours: a look-alike name, a file with our pattern, and another app's folder.
    let other = root.path().join("yappers.moved-backup");
    fs::create_dir_all(&other).unwrap();
    fs::write(root.path().join("yappers.moved-5"), b"a file").unwrap();
    let unrelated = root.path().join("notes.moved-20261006-141320");
    fs::create_dir_all(&unrelated).unwrap();

    let app = password_account(&data_dir, "app password");
    app.unlock_app_password(password("app password"), T0)
        .await
        .unwrap();
    app.begin_deadhand_wipe().await.unwrap();
    // The keys go first, the moved-aside ones too.
    assert!(!moved.join("vault").exists());
    drop(app);

    assert_eq!(
        deadhand_start(&data_dir, T0, &[], None).await.unwrap(),
        DeadhandStart::FinishedWipe
    );
    assert!(entries(&data_dir).is_empty());
    assert_eq!(
        entries(root.path()),
        [
            "notes.moved-20261006-141320",
            "yappers",
            "yappers.moved-5",
            "yappers.moved-backup",
        ]
    );
}

#[tokio::test]
async fn the_wipe_deletes_the_logs_and_the_staged_webview_profile_after_the_keys() {
    let directory = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    fs::create_dir_all(profile.path().join("IndexedDB")).unwrap();
    fs::write(
        profile
            .path()
            .join("IndexedDB")
            .join("yappers-device-inbox"),
        b"who and when",
    )
    .unwrap();
    fs::create_dir_all(directory.path().join("logs")).unwrap();
    fs::write(directory.path().join("logs").join("app.log"), b"line").unwrap();
    fs::write(directory.path().join("logs").join("app.1.log"), b"line").unwrap();
    drop(password_account(directory.path(), "app password"));
    write_wipe_marker(directory.path()).unwrap();
    assert!(directory.path().join("vault").exists());

    assert_eq!(
        deadhand_start(directory.path(), T0, &[], Some(profile.path()))
            .await
            .unwrap(),
        DeadhandStart::FinishedWipe
    );

    assert!(entries(directory.path()).is_empty());
    assert!(!profile.path().exists());
}

/// P0: a profile the wipe cannot take leaves no wipe-incomplete marker and never
/// quarantines the store. A new account made after the wipe survives later starts.
#[cfg(any(windows, unix))]
#[tokio::test]
async fn a_profile_staging_failure_never_keeps_the_wipe_incomplete() {
    let directory = tempfile::tempdir().unwrap();
    let profile_root = tempfile::tempdir().unwrap();
    let profile = profile_root.path().join("webview");
    fs::create_dir_all(profile.join("IndexedDB")).unwrap();
    let inbox = profile.join("IndexedDB").join("yappers-device-inbox");
    fs::write(&inbox, b"who and when").unwrap();
    let held = block_profile_move(&profile, &inbox);
    drop(password_account(directory.path(), "app password"));
    write_wipe_marker(directory.path()).unwrap();

    assert_eq!(
        deadhand_start(directory.path(), T0, &[], Some(&profile))
            .await
            .unwrap(),
        DeadhandStart::FinishedWipe
    );

    assert!(
        !directory.path().join(WIPE_INCOMPLETE_FILE).exists(),
        "the profile must not keep the wipe incomplete"
    );
    assert!(directory.path().join(WEBVIEW_PROFILE_PENDING_FILE).exists());
    assert!(profile.exists(), "the held profile is left where it is");

    drop(held);
    // A new account after the wipe: its store must survive the retry starts.
    drop(password_account(directory.path(), "new password"));
    let store = directory.path().join("hub.redb");
    assert!(store.is_file());
    for _ in 0..2 {
        assert_eq!(
            deadhand_start(directory.path(), T0, &[], Some(&profile))
                .await
                .unwrap(),
            DeadhandStart::Continue
        );
        assert!(store.is_file());
        assert!(!directory.path().join(WIPE_INCOMPLETE_FILE).exists());
    }
}

/// Makes the staging rename fail as a running WebView's folder does: a held
/// file on Windows, a parent the process may not write on Unix.
#[cfg(windows)]
fn block_profile_move(_profile: &Path, inbox: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;

    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(inbox)
        .unwrap()
}

#[cfg(unix)]
fn block_profile_move(profile: &Path, _inbox: &Path) -> ReadOnlyDirectory {
    use std::os::unix::fs::PermissionsExt;

    let parent = profile.parent().unwrap().to_path_buf();
    let original = fs::metadata(&parent).unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_mode(0o555);
    fs::set_permissions(&parent, read_only).unwrap();
    ReadOnlyDirectory { parent, original }
}

#[cfg(unix)]
struct ReadOnlyDirectory {
    parent: PathBuf,
    original: fs::Permissions,
}

#[cfg(unix)]
impl Drop for ReadOnlyDirectory {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.parent, self.original.clone());
    }
}

/// The profile-only retry takes the profile at the next start, before any window,
/// deletes it there and clears its own marker; the store is never touched.
#[test]
fn the_profile_only_retry_stages_the_profile_at_the_next_start_and_clears_its_marker() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("yappers");
    fs::create_dir_all(&directory).unwrap();
    let profile = root.path().join("webview");
    fs::create_dir_all(profile.join("IndexedDB")).unwrap();
    fs::write(
        profile.join("IndexedDB").join("yappers-device-inbox"),
        b"who and when",
    )
    .unwrap();
    fs::write(directory.join(WEBVIEW_PROFILE_PENDING_FILE), []).unwrap();
    // A store made after the wipe: the retry must not touch it.
    drop(password_account(&directory, "new password"));
    let store = fs::read(directory.join("hub.redb")).unwrap();

    retry_pending_webview_profile(&directory, &profile).unwrap();

    assert!(!profile.exists());
    assert!(!directory.join(WEBVIEW_PROFILE_PENDING_FILE).exists());
    assert_eq!(fs::read(directory.join("hub.redb")).unwrap(), store);
    assert!(staged_profiles(&directory).is_empty());
}

/// The staged name carries a stamp and a counter: a taken name moves the counter
/// on, and an exhausted set refuses instead of falling back to an existing folder.
#[test]
fn a_staged_profile_name_is_never_one_that_already_exists() {
    let directory = tempfile::tempdir().unwrap();
    let first = unique_staged_profile(directory.path(), T0).unwrap();
    assert_eq!(
        first,
        directory
            .path()
            .join(format!("{STAGED_WEBVIEW_PROFILE}-{T0}"))
    );
    fs::create_dir(&first).unwrap();
    let second = unique_staged_profile(directory.path(), T0).unwrap();
    assert_eq!(
        second,
        directory
            .path()
            .join(format!("{STAGED_WEBVIEW_PROFILE}-{T0}-2"))
    );
    for attempt in 2..=STAGED_PROFILE_ATTEMPTS {
        fs::create_dir(
            directory
                .path()
                .join(format!("{STAGED_WEBVIEW_PROFILE}-{T0}-{attempt}")),
        )
        .unwrap();
    }
    assert!(
        unique_staged_profile(directory.path(), T0)
            .is_err_and(|error| error.kind() == ErrorKind::AlreadyExists)
    );
}

#[test]
fn a_pending_wipe_is_read_without_arming_it() {
    let directory = tempfile::tempdir().unwrap();
    assert!(!deadhand_wipe_pending(directory.path(), T0));
    write_wipe_marker(directory.path()).unwrap();
    assert!(deadhand_wipe_pending(directory.path(), T0));
    fs::remove_file(directory.path().join(WIPE_MARKER_FILE)).unwrap();

    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..StoredDeadhand::default()
        },
    );
    let due = T0 + 3 * DAY_MS;
    assert!(!deadhand_wipe_pending(directory.path(), due));
    assert!(
        !armed(directory.path()),
        "reading a pending wipe must not arm it"
    );
    let progress = Progress {
        anchor_ms: T0,
        counted_ms: 3 * DAY_MS,
        wall_only_ms: 3 * DAY_MS,
        seen_ms: due,
        // The read at `due` above opened the elapsed counter there.
        counter_ms: Some(0),
        grace_ms: Some(0),
    };
    progress.store(directory.path()).unwrap();
    assert!(!deadhand_wipe_pending(
        directory.path(),
        due + WIPE_GRACE_MS - 1
    ));
    assert!(deadhand_wipe_pending(directory.path(), due + WIPE_GRACE_MS));
}

#[cfg(windows)]
#[test]
fn a_webview_profile_that_is_a_junction_is_left_alone() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path().join("yappers");
    fs::create_dir_all(&data).unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("keep"), b"keep").unwrap();
    let profile = directory.path().join("webview");
    let created = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&profile)
        .arg(outside.path())
        .output()
        .unwrap();
    assert!(created.status.success());

    stage_webview_profile(&data, &profile).unwrap();

    assert!(outside.path().join("keep").exists());
    assert!(profile.exists());
    assert!(staged_profiles(&data).is_empty());
    fs::remove_dir(&profile).unwrap();
}

#[tokio::test]
async fn wiping_a_closed_slot_takes_its_folder_and_its_moved_aside_siblings() {
    let root = tempfile::tempdir().unwrap();
    let slot = "9f3c2a1b7d4e5f60";
    let data_dir = root.path().join(slot);
    let moved = root.path().join(format!("{slot}.moved-20261006-141320"));
    drop(password_account(&data_dir, "app password"));
    drop(password_account(&moved, "old password"));
    // Look-alikes a closed wipe must not touch.
    let lookalike = root.path().join(format!("{slot}.moved-backup"));
    fs::create_dir_all(&lookalike).unwrap();
    let unrelated = root.path().join("other.moved-20261006-141320");
    fs::create_dir_all(&unrelated).unwrap();

    wipe_closed_data_dir(&data_dir).await.unwrap();

    assert!(!data_dir.exists());
    assert!(!moved.exists());
    assert!(lookalike.exists());
    assert!(unrelated.exists());
}

#[tokio::test]
async fn a_closed_wipe_cut_short_at_each_crash_point_is_finished_at_the_next_start() {
    for destroy_keys_first in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let app = password_account(directory.path(), "app password");
        if destroy_keys_first {
            destroy_keys(directory.path()).await.unwrap();
        }
        // The marker is the first durable step; a crash before or after the
        // keys both leave this same state behind.
        write_wipe_marker(directory.path()).unwrap();
        drop(app);
        if destroy_keys_first {
            assert!(!directory.path().join("vault").exists());
        } else {
            assert!(directory.path().join("vault").exists());
        }

        assert_eq!(
            deadhand_start(directory.path(), T0, &[], None)
                .await
                .unwrap(),
            DeadhandStart::FinishedWipe
        );
        assert!(entries(directory.path()).is_empty());
    }
}

#[tokio::test]
async fn a_closed_wipe_refuses_a_file_and_ignores_a_missing_folder() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("9f3c2a1b7d4e5f60");
    wipe_closed_data_dir(&missing).await.unwrap();

    let file = root.path().join("not-a-slot");
    fs::write(&file, b"keep").unwrap();
    assert!(
        wipe_closed_data_dir(&file)
            .await
            .is_err_and(|error| matches!(error, DeadhandError::Io { .. }))
    );
    assert_eq!(fs::read(&file).unwrap(), b"keep");
}

/// A password vault everywhere, and a keystore-protected vault on Windows so
/// the credential check is real there.
fn sealed_account(directory: &Path) -> HubApp {
    {
        let app = HubApp::open(Some(directory)).unwrap();
        #[cfg(windows)]
        app.create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        #[cfg(not(windows))]
        app.create_account(InitialVaultProtector::Password(&password("app password")))
            .unwrap();
    }
    HubApp::open(Some(directory)).unwrap()
}

/// Finding 6: a re-seal journal holds frozen records with their own keystore
/// credentials; the wipe removes it and its unfinished temporary with the keys.
#[cfg(windows)]
#[tokio::test]
async fn a_wipe_removes_a_re_seal_journal_and_its_temporary() {
    let directory = tempfile::tempdir().unwrap();
    let app = sealed_account(directory.path());
    let identity = app.store().local_identity().unwrap().unwrap();
    crate::app_password::interrupt_app_password_reseal_at(
        identity.account_id(),
        crate::app_password::ResealStage::BetweenFiles,
    );
    assert!(
        app.set_app_password(None, password("new password"), T0)
            .await
            .is_err()
    );
    let journal = app
        .store()
        .data_dir()
        .join(crate::app_password::SWAP_JOURNAL_FILE);
    let temporary = app
        .store()
        .data_dir()
        .join(crate::app_password::SWAP_JOURNAL_TEMP);
    assert!(journal.is_file(), "the crash point left the journal");
    fs::write(&temporary, b"unfinished").unwrap();

    app.begin_deadhand_wipe().await.unwrap();

    assert!(!journal.exists(), "the wipe removes the re-seal journal");
    assert!(
        !temporary.exists(),
        "the wipe removes the unfinished journal temporary"
    );
    assert!(!directory.path().join("vault").exists());
}

/// A store still open in this process owns its files and keys: the wipe refuses
/// before the marker, keeps the vault and credential usable, and only wipes
/// once the store is dropped.
#[tokio::test]
async fn a_closed_wipe_refuses_a_directory_whose_store_is_open() {
    let directory = tempfile::tempdir().unwrap();
    let app = sealed_account(directory.path());
    let store_file = directory.path().join("hub.redb");
    let vault_records = read_vault_records(directory.path()).unwrap();
    assert!(store_file.is_file());
    assert!(!vault_records.is_empty());

    let error = wipe_closed_data_dir(directory.path()).await.unwrap_err();
    assert!(matches!(
        error,
        DeadhandError::Store(StoreError::DataDirLocked(_))
    ));
    assert!(!directory.path().join(WIPE_MARKER_FILE).exists());
    assert!(!directory.path().join(WIPE_INCOMPLETE_FILE).exists());
    assert!(store_file.is_file());
    assert!(directory.path().join("vault").is_dir());
    assert_eq!(
        read_vault_records(directory.path()).unwrap().len(),
        vault_records.len()
    );

    // The key it would have destroyed still opens its vault.
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    #[cfg(windows)]
    app.unlock_local_root_platform_user().await.unwrap().lock();
    #[cfg(not(windows))]
    app.unlock_app_password(password("app password"), T0)
        .await
        .unwrap();
    drop(app);

    wipe_closed_data_dir(directory.path()).await.unwrap();
    assert!(!directory.path().exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_closed_wipe_refuses_a_symlinked_directory_and_leaves_its_target() {
    let root = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    fs::write(target.path().join("keep"), b"keep").unwrap();
    let link = root.path().join("9f3c2a1b7d4e5f60");
    std::os::unix::fs::symlink(target.path(), &link).unwrap();

    assert!(wipe_closed_data_dir(&link).await.is_err());
    assert_eq!(fs::read(target.path().join("keep")).unwrap(), b"keep");
    assert!(!target.path().join(WIPE_MARKER_FILE).exists());
}

#[cfg(windows)]
#[tokio::test]
async fn a_closed_wipe_refuses_a_junction_and_leaves_its_target() {
    let root = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    fs::write(target.path().join("keep"), b"keep").unwrap();
    let junction = root.path().join("9f3c2a1b7d4e5f60");
    let created = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(target.path())
        .output()
        .unwrap();
    assert!(created.status.success());

    assert!(wipe_closed_data_dir(&junction).await.is_err());
    assert_eq!(fs::read(target.path().join("keep")).unwrap(), b"keep");
    assert!(!target.path().join(WIPE_MARKER_FILE).exists());
    fs::remove_dir(&junction).unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn the_wipe_never_follows_a_junction_with_a_moved_aside_name() {
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("yappers");
    fs::create_dir_all(&data_dir).unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("keep"), b"keep").unwrap();
    let junction = root.path().join("yappers.moved-1791234567");
    let created = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(outside.path())
        .output()
        .unwrap();
    assert!(created.status.success());
    write_wipe_marker(&data_dir).unwrap();

    assert_eq!(
        deadhand_start(&data_dir, T0, &[], None).await.unwrap(),
        DeadhandStart::FinishedWipe
    );
    assert!(outside.path().join("keep").exists());
    fs::remove_dir(&junction).unwrap();
}

#[tokio::test]
async fn a_wipe_cut_short_right_after_its_marker_is_finished_at_the_next_start() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "app password");
    // A crash right after the marker: the keys are still there.
    write_wipe_marker(directory.path()).unwrap();
    drop(app);
    assert!(directory.path().join("vault").exists());

    assert_eq!(
        deadhand_start(directory.path(), T0, &[], None)
            .await
            .unwrap(),
        DeadhandStart::FinishedWipe
    );
    assert!(entries(directory.path()).is_empty());
}

#[tokio::test]
async fn the_inactivity_timer_wipes_at_the_start_once_its_period_passed() {
    let directory = tempfile::tempdir().unwrap();
    drop(password_account(directory.path(), "app password"));
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..StoredDeadhand::default()
        },
    );
    fs::write(directory.path().join("startup.lock"), b"").unwrap();

    let due = T0 + 3 * DAY_MS;
    assert_eq!(
        deadhand_start(directory.path(), due - 1, &["startup.lock"], None)
            .await
            .unwrap(),
        DeadhandStart::Continue
    );
    assert!(directory.path().join("vault").exists());
    // A clock moved back before the last unlock never wipes.
    assert_eq!(
        deadhand_start(directory.path(), T0 - DAY_MS, &["startup.lock"], None)
            .await
            .unwrap(),
        DeadhandStart::Continue
    );
    // The clock alone never wipes: the first start past the period arms the wipe.
    assert_eq!(
        deadhand_start(directory.path(), due, &["startup.lock"], None)
            .await
            .unwrap(),
        DeadhandStart::Continue
    );
    assert!(directory.path().join("vault").exists());
    assert_eq!(
        deadhand_start(
            directory.path(),
            due + WIPE_GRACE_MS - 1,
            &["startup.lock"],
            None
        )
        .await
        .unwrap(),
        DeadhandStart::Continue
    );
    assert_eq!(
        deadhand_start(
            directory.path(),
            due + WIPE_GRACE_MS,
            &["startup.lock"],
            None
        )
        .await
        .unwrap(),
        DeadhandStart::InactivityWipe
    );
    // What the calling process holds stays; everything else is gone.
    assert_eq!(entries(directory.path()), ["startup.lock"]);
}

/// #16: a clock that jumped forward once arms the wipe, and a clock set right again before the
/// grace ends never wipes; an arming left from an earlier period arms anew.
#[tokio::test]
async fn a_clock_jump_alone_never_wipes() {
    let directory = tempfile::tempdir().unwrap();
    drop(password_account(directory.path(), "app password"));
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..StoredDeadhand::default()
        },
    );
    let jumped = T0 + 400 * DAY_MS;
    let start = |now_ms| deadhand_start(directory.path(), now_ms, &[], None);
    assert_eq!(start(jumped).await.unwrap(), DeadhandStart::Continue);
    assert_eq!(start(T0 + DAY_MS).await.unwrap(), DeadhandStart::Continue);
    assert_eq!(
        start(T0 + DAY_MS + WIPE_GRACE_MS).await.unwrap(),
        DeadhandStart::Continue
    );
    // A progress that does not read counts anew from the last unlock.
    fs::write(
        directory.path().join(PROGRESS_FILE),
        (T0 - DAY_MS).to_be_bytes(),
    )
    .unwrap();
    let due = T0 + 3 * DAY_MS;
    assert_eq!(start(due).await.unwrap(), DeadhandStart::Continue);
    assert!(directory.path().join("vault").exists());
}

/// Whether the inactivity wipe of `directory` is armed.
fn armed(directory: &Path) -> bool {
    fs::read(directory.join(PROGRESS_FILE))
        .ok()
        .and_then(|bytes| Progress::decode(&bytes))
        .is_some_and(|progress| progress.grace_ms.is_some())
}

/// Runs the rest of a test on a monotonic clock at `monotonic_ms` ([`monotonic_now`]).
fn at_monotonic(monotonic_ms: u64) {
    TEST_MONOTONIC_MS.with(|cell| cell.set(Some(monotonic_ms)));
}

/// CLK-A7: a wall clock that jumps years ahead while the app runs counts as wall-only time, as a
/// suspend does, and arms the wipe; set right again before the grace ends, it takes the jump
/// back: no wipe, a day on or later. Real inactivity, on the monotonic clock, still wipes.
#[test]
fn a_forward_wall_jump_corrected_while_running_never_wipes() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..StoredDeadhand::default()
        },
    );
    let hour = 60 * 60 * 1_000;
    at_monotonic(0);
    assert!(!app.deadhand_inactivity_due(T0 + hour));
    at_monotonic(hour);
    assert!(!app.deadhand_inactivity_due(T0 + 4 * 365 * DAY_MS));
    assert!(
        armed(directory.path()),
        "the jump counts as a suspend would"
    );
    at_monotonic(2 * hour);
    assert!(!app.deadhand_inactivity_due(T0 + 2 * hour));
    assert!(
        !armed(directory.path()),
        "set right, the jump is taken back"
    );
    at_monotonic(2 * hour + WIPE_GRACE_MS);
    assert!(!app.deadhand_inactivity_due(T0 + 2 * hour + WIPE_GRACE_MS));

    // Three days of real inactivity in all arm it, and a grace more wipes.
    at_monotonic(3 * DAY_MS);
    assert!(!app.deadhand_inactivity_due(T0 + 3 * DAY_MS));
    assert!(armed(directory.path()));
    at_monotonic(3 * DAY_MS + WIPE_GRACE_MS);
    assert!(app.deadhand_inactivity_due(T0 + 3 * DAY_MS + WIPE_GRACE_MS));
    TEST_MONOTONIC_MS.with(|cell| cell.set(None));
}

/// CLK-A7 re-review: two forward jumps while the app runs -- one past the period, one past the
/// grace -- never wipe: armed, the grace passes on the monotonic clock, so no wipe comes before a
/// real grace has run.
#[test]
fn two_forward_jumps_while_running_never_wipe_before_a_real_grace() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..StoredDeadhand::default()
        },
    );
    let hour = 60 * 60 * 1_000;
    at_monotonic(0);
    assert!(!app.deadhand_inactivity_due(T0 + hour));
    at_monotonic(60_000);
    assert!(!app.deadhand_inactivity_due(T0 + 4 * DAY_MS));
    assert!(armed(directory.path()));
    at_monotonic(120_000);
    assert!(!app.deadhand_inactivity_due(T0 + 6 * DAY_MS));
    at_monotonic(60_000 + WIPE_GRACE_MS - 1);
    assert!(!app.deadhand_inactivity_due(T0 + 6 * DAY_MS + WIPE_GRACE_MS - 1));
    at_monotonic(60_000 + WIPE_GRACE_MS);
    assert!(app.deadhand_inactivity_due(T0 + 6 * DAY_MS + WIPE_GRACE_MS));
    TEST_MONOTONIC_MS.with(|cell| cell.set(None));
}

/// CLK-A7 review: a laptop suspended with the app open and locked stops the monotonic clock
/// while the wall clock runs on. The suspended days count: the wipe arms on waking past the
/// period and wipes a grace later.
#[test]
fn a_suspend_with_the_app_open_counts() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..StoredDeadhand::default()
        },
    );
    let hour = 60 * 60 * 1_000;
    at_monotonic(0);
    assert!(!app.deadhand_inactivity_due(T0 + hour));
    // Ten days suspended: the monotonic clock moved a minute.
    at_monotonic(60_000);
    assert!(!app.deadhand_inactivity_due(T0 + 10 * DAY_MS));
    assert!(armed(directory.path()));
    at_monotonic(60_000 + WIPE_GRACE_MS);
    assert!(app.deadhand_inactivity_due(T0 + 10 * DAY_MS + WIPE_GRACE_MS));
    TEST_MONOTONIC_MS.with(|cell| cell.set(None));
}

/// CLK-A7 review: a wall clock set back a day every day takes back no time the monotonic clock
/// counted, so the wipe still comes on time.
#[test]
fn a_clock_set_back_every_day_still_wipes_on_time() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..StoredDeadhand::default()
        },
    );
    let hour = 60 * 60 * 1_000;
    at_monotonic(0);
    assert!(!app.deadhand_inactivity_due(T0 + hour));
    // Each day the wall clock is set back to the same time.
    for day in 1..=3 {
        at_monotonic(day * DAY_MS);
        assert!(!app.deadhand_inactivity_due(T0 + hour));
    }
    assert!(armed(directory.path()), "three real days arm it");
    at_monotonic(4 * DAY_MS);
    assert!(app.deadhand_inactivity_due(T0 + hour));
    TEST_MONOTONIC_MS.with(|cell| cell.set(None));
}

/// CLK-A7: a wall clock set back after a jump forward armed the wipe takes the jump back: the
/// real deadline still wipes, never years later; and an unlock dated on a clock since set back
/// postpones the wipe by one period at most.
#[tokio::test]
async fn a_clock_set_back_never_postpones_the_real_deadline() {
    let directory = tempfile::tempdir().unwrap();
    drop(password_account(directory.path(), "app password"));
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..StoredDeadhand::default()
        },
    );
    let start = |now_ms| deadhand_start(directory.path(), now_ms, &[], None);
    assert_eq!(
        start(T0 + 400 * DAY_MS).await.unwrap(),
        DeadhandStart::Continue
    );
    assert!(armed(directory.path()));
    assert_eq!(start(T0 + DAY_MS).await.unwrap(), DeadhandStart::Continue);
    assert!(
        !armed(directory.path()),
        "the jump back takes the arming back"
    );
    let due = T0 + 3 * DAY_MS;
    assert_eq!(start(due).await.unwrap(), DeadhandStart::Continue);
    assert_eq!(
        start(due + WIPE_GRACE_MS).await.unwrap(),
        DeadhandStart::InactivityWipe
    );

    let directory = tempfile::tempdir().unwrap();
    drop(password_account(directory.path(), "app password"));
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0 + 300 * DAY_MS,
            ..StoredDeadhand::default()
        },
    );
    let start = |now_ms| deadhand_start(directory.path(), now_ms, &[], None);
    assert_eq!(start(T0).await.unwrap(), DeadhandStart::Continue);
    assert_eq!(
        start(T0 + 3 * DAY_MS).await.unwrap(),
        DeadhandStart::Continue
    );
    assert_eq!(
        start(T0 + 3 * DAY_MS + WIPE_GRACE_MS).await.unwrap(),
        DeadhandStart::InactivityWipe
    );
}

#[tokio::test]
async fn the_inactivity_timer_counts_from_the_last_unlock_or_presence() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "app password");
    // With the timer off, a presence writes nothing.
    app.record_deadhand_presence(T0).unwrap();
    assert!(!directory.path().join(SETTINGS_FILE).exists());
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..StoredDeadhand::default()
        },
    );
    // Past the period the first check arms the wipe, and one a grace later wipes.
    assert!(!app.deadhand_inactivity_due(T0 + 3 * DAY_MS));
    assert!(app.deadhand_inactivity_due(T0 + 3 * DAY_MS + WIPE_GRACE_MS));

    // An unlock disarms it and counts the period again.
    app.unlock_app_password(password("app password"), T0 + 2 * DAY_MS)
        .await
        .unwrap();
    assert!(!app.deadhand_inactivity_due(T0 + 3 * DAY_MS + WIPE_GRACE_MS));
    assert!(!app.deadhand_inactivity_due(T0 + 5 * DAY_MS));
    assert!(app.deadhand_inactivity_due(T0 + 5 * DAY_MS + WIPE_GRACE_MS));
    app.record_deadhand_presence(T0 + 4 * DAY_MS).unwrap();
    assert!(!app.deadhand_inactivity_due(T0 + 5 * DAY_MS + WIPE_GRACE_MS));
    assert_eq!(
        app.deadhand_settings().unwrap().wipe_due_at_ms(),
        Some(T0 + 7 * DAY_MS + WIPE_GRACE_MS)
    );
}

#[tokio::test]
async fn two_devices_of_one_account_keep_their_own_deadhand() {
    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
                            abandon abandon abandon about";
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    for directory in [first.path(), second.path()] {
        let app = HubApp::open(Some(directory)).unwrap();
        app.create_seeded_account_fixture(
            MNEMONIC,
            InitialVaultProtector::Password(&password("app password")),
        )
        .unwrap();
    }
    store(
        first.path(),
        StoredDeadhand {
            duress: Some(verifier("duress password")),
            ..StoredDeadhand::default()
        },
    );
    let second_app = HubApp::open(Some(second.path())).unwrap();
    assert!(matches!(
        second_app
            .unlock_app_password(password("duress password"), T0)
            .await,
        Err(AppPasswordError::Wrong { .. })
    ));

    let first_app = HubApp::open(Some(first.path())).unwrap();
    first_app.begin_deadhand_wipe().await.unwrap();
    drop(first_app);
    deadhand_start(first.path(), T0, &[], None).await.unwrap();
    assert!(entries(first.path()).is_empty());
    second_app
        .unlock_app_password(password("app password"), T0 + 600_000)
        .await
        .unwrap();
    assert!(second_app.store().local_identity().unwrap().is_some());
}

#[cfg(windows)]
mod windows {
    use super::*;

    #[tokio::test]
    async fn the_recovery_words_turn_the_triggers_on_and_no_proof_turns_them_off() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        app.create_account_platform_user(Some(&password("app password")))
            .await
            .unwrap();
        let root = app.unlock_local_root_platform_user().await.unwrap();
        let phrase = root.backup_words();
        root.lock();
        let words = phrase.split_whitespace().collect::<Vec<_>>();
        let right = [(1, words[1]), (6, words[6]), (11, words[11])];

        let wrong = [(1, "notaword"), (6, words[6]), (11, words[11])];
        assert!(matches!(
            app.set_deadhand_panic(
                password("app password"),
                Some("Control+Alt+KeyP".to_owned()),
                Some(DeadhandRecoveryProof::Words(wrong)),
                T0,
            )
            .await,
            Err(DeadhandError::RecoveryWordsWrong)
        ));
        let repeated = [(1, words[1]), (1, words[1]), (11, words[11])];
        assert!(matches!(
            app.set_deadhand_panic(
                password("app password"),
                Some("Control+Alt+KeyP".to_owned()),
                Some(DeadhandRecoveryProof::Words(repeated)),
                T0 + 600_000,
            )
            .await,
            Err(DeadhandError::RecoveryWordsWrong)
        ));
        let panic = app
            .set_deadhand_panic(
                password("app password"),
                Some("Control+Alt+KeyP".to_owned()),
                Some(DeadhandRecoveryProof::Words(right)),
                T0 + 1_200_000,
            )
            .await
            .unwrap();
        assert_eq!(panic.panic_shortcut(), Some("Control+Alt+KeyP"));
        let duress = app
            .set_deadhand_duress(
                password("app password"),
                Some(password("duress password")),
                Some(DeadhandRecoveryProof::Words(right)),
                T0 + 1_800_000,
            )
            .await
            .unwrap();
        assert!(duress.duress_set() && duress.panic_shortcut().is_some());
        let timer = app
            .set_deadhand_inactivity(
                password("app password"),
                Some(90),
                Some(DeadhandRecoveryProof::Words(right)),
                T0 + 2_400_000,
            )
            .await
            .unwrap();
        assert_eq!(timer.last_unlocked_ms(), Some(T0 + 2_400_000));
        assert_eq!(app.deadhand_settings().unwrap(), timer);

        for off in [
            app.set_deadhand_panic(password("app password"), None, None, T0 + 3_000_000)
                .await,
            app.set_deadhand_duress(password("app password"), None, None, T0 + 3_600_000)
                .await,
            app.set_deadhand_inactivity(password("app password"), None, None, T0 + 4_200_000)
                .await,
        ] {
            off.unwrap();
        }
        assert_eq!(
            app.deadhand_settings().unwrap(),
            DeadhandSettings::default()
        );
    }
}

#[test]
fn pending_presence_is_authoritative_and_retries_without_renewing_at_retry_time() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..Default::default()
        },
    );
    let staging = directory.path().join(STAGED_SETTINGS_FILE);
    fs::create_dir(&staging).unwrap();
    let activity = T0 + 5 * DAY_MS / 2;
    assert!(app.record_deadhand_presence(activity).is_ok());
    assert_eq!(
        app.deadhand_settings().unwrap().last_unlocked_ms(),
        Some(activity)
    );
    assert_eq!(
        load_settings_file(directory.path())
            .unwrap()
            .last_unlocked_ms,
        T0
    );
    assert!(!app.deadhand_inactivity_due(T0 + 3 * DAY_MS));
    assert!(!app.deadhand_inactivity_due(T0 + 4 * DAY_MS));
    // A persistent write fault cannot turn retries into fresh activity forever.
    assert!(!app.deadhand_inactivity_due(activity + 3 * DAY_MS));
    assert!(app.deadhand_inactivity_due(activity + 4 * DAY_MS));
    fs::remove_dir(&staging).unwrap();
    assert!(app.deadhand_inactivity_due(activity + 4 * DAY_MS));
    assert_eq!(
        load_settings(directory.path()).unwrap().last_unlocked_ms,
        activity
    );
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        app.deadhand_settings().unwrap().last_unlocked_ms(),
        Some(activity)
    );
}

#[test]
fn a_locked_due_check_saves_pending_presence_after_the_fault_clears() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..Default::default()
        },
    );
    let staging = directory.path().join(STAGED_SETTINGS_FILE);
    fs::create_dir(&staging).unwrap();
    let activity = T0 + 5 * DAY_MS / 2;
    assert!(app.record_deadhand_presence(activity).is_ok());
    fs::remove_dir(&staging).unwrap();
    assert!(!app.deadhand_inactivity_due(T0 + 4 * DAY_MS));
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        app.deadhand_settings().unwrap().last_unlocked_ms(),
        Some(activity)
    );
    assert!(!app.deadhand_inactivity_due(activity + 3 * DAY_MS));
    assert!(app.deadhand_inactivity_due(activity + 4 * DAY_MS));
}

#[tokio::test]
async fn a_wrong_password_cannot_create_pending_unlock_activity() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "right");
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..Default::default()
        },
    );
    let staging = directory.path().join(STAGED_SETTINGS_FILE);
    fs::create_dir(&staging).unwrap();
    assert!(
        app.unlock_app_password(password("wrong"), T0 + 5 * DAY_MS / 2)
            .await
            .is_err()
    );
    assert!(
        app.app_password
            .deadhand_pending_activity
            .lock()
            .unwrap()
            .is_none()
    );
    assert!(!app.deadhand_inactivity_due(T0 + 3 * DAY_MS));
    assert!(app.deadhand_inactivity_due(T0 + 4 * DAY_MS));
}

#[test]
fn the_final_flush_repairs_settings_without_renewing_activity() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..Default::default()
        },
    );
    let staging = directory.path().join(STAGED_SETTINGS_FILE);
    fs::create_dir(&staging).unwrap();
    let activity = T0 + 2 * DAY_MS;
    app.record_deadhand_presence(activity).unwrap();
    assert_eq!(
        load_settings_file(directory.path())
            .unwrap()
            .last_unlocked_ms,
        T0
    );
    fs::remove_dir(staging).unwrap();
    app.flush_deadhand_activity().unwrap();
    assert_eq!(
        load_settings_file(directory.path())
            .unwrap()
            .last_unlocked_ms,
        activity
    );
    assert!(!directory.path().join(ACTIVITY_FILE).exists());
    assert!(
        app.app_password
            .deadhand_pending_activity
            .lock()
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn durable_activity_supersedes_arming_from_before_the_unlock_after_restart() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..Default::default()
        },
    );
    assert!(!app.deadhand_inactivity_due(T0 + 3 * DAY_MS));
    let old_arming = fs::read(directory.path().join(PROGRESS_FILE)).unwrap();
    fs::create_dir(directory.path().join(STAGED_SETTINGS_FILE)).unwrap();
    app.record_deadhand_presence(T0 + 3 * DAY_MS + 1).unwrap();
    // Model an old arming unlink not surviving a crash. The durable activity must win.
    fs::write(directory.path().join(PROGRESS_FILE), old_arming).unwrap();
    drop(app);
    assert_eq!(
        deadhand_start(directory.path(), T0 + 4 * DAY_MS, &[], None)
            .await
            .unwrap(),
        DeadhandStart::Continue
    );
    assert!(directory.path().join(PROGRESS_FILE).exists());
    assert!(
        !armed(directory.path()),
        "the old unlock's arming does not count"
    );
}

#[test]
fn a_saved_forward_clock_excursion_is_replaced_by_corrected_presence_on_both_paths() {
    for blocked_settings in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        store(
            directory.path(),
            StoredDeadhand {
                inactivity_days: Some(3),
                last_unlocked_ms: T0,
                ..Default::default()
            },
        );
        let staging = directory.path().join(STAGED_SETTINGS_FILE);
        if blocked_settings {
            fs::create_dir(&staging).unwrap();
        }
        app.record_deadhand_presence(T0 + 300 * DAY_MS).unwrap();
        let corrected = T0 + DAY_MS;
        app.record_deadhand_presence(corrected).unwrap();
        drop(app);
        let app = HubApp::open(Some(directory.path())).unwrap();
        assert_eq!(
            app.deadhand_settings().unwrap().last_unlocked_ms(),
            Some(corrected)
        );
        if blocked_settings {
            fs::remove_dir(staging).unwrap();
        }
        assert!(!app.deadhand_inactivity_due(corrected + 3 * DAY_MS));
        assert!(app.deadhand_inactivity_due(corrected + 4 * DAY_MS));
    }
}

#[tokio::test]
async fn an_authenticated_trigger_change_can_correct_a_saved_future_activity() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "right");
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0 + 300 * DAY_MS,
            ..Default::default()
        },
    );
    let settings = app
        .set_deadhand_inactivity(password("right"), Some(3), None, T0)
        .await
        .unwrap();
    assert_eq!(settings.last_unlocked_ms(), Some(T0));
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        app.deadhand_settings().unwrap().last_unlocked_ms(),
        Some(T0)
    );
}

#[test]
fn only_unsaved_pending_activity_is_kept_above_an_older_concurrent_presence() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..Default::default()
        },
    );
    let staging = directory.path().join(STAGED_ACTIVITY_FILE);
    fs::create_dir(&staging).unwrap();
    let unexpected = staging.join("unexpected-content");
    fs::write(&unexpected, b"do not recursively delete profile contents").unwrap();
    let activity = T0 + DAY_MS;
    assert!(app.record_deadhand_presence(activity).is_err());
    assert!(app.record_deadhand_presence(activity - 1).is_err());
    assert_eq!(
        app.deadhand_settings().unwrap().last_unlocked_ms(),
        Some(activity)
    );
    assert!(unexpected.exists());
    fs::remove_file(unexpected).unwrap();
    fs::remove_dir(staging).unwrap();
    app.flush_deadhand_activity().unwrap();
    assert_eq!(
        load_settings_file(directory.path())
            .unwrap()
            .last_unlocked_ms,
        activity
    );
}

#[tokio::test]
async fn a_failed_partial_or_complete_marker_write_is_removed_before_returning() {
    for bytes in [&b"HUB"[..], &WIPE_MARKER[..]] {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        store(
            directory.path(),
            StoredDeadhand {
                inactivity_days: Some(3),
                last_unlocked_ms: T0,
                ..Default::default()
            },
        );
        let keep = directory.path().join("private-data");
        fs::write(&keep, b"must survive a refused wipe").unwrap();
        let result = write_wipe_marker_using(directory.path(), |file| {
            file.write_all(bytes)?;
            Err(std::io::Error::other(
                "injected failure after marker creation",
            ))
        });
        assert!(result.is_err());
        assert!(!wipe_marker_present(directory.path()).unwrap());
        // Activity after the refusal cancels the old due decision across restart too.
        app.record_deadhand_presence(T0 + DAY_MS).unwrap();
        drop(app);
        assert_eq!(
            deadhand_start(directory.path(), T0 + 2 * DAY_MS, &[], None)
                .await
                .unwrap(),
            DeadhandStart::Continue
        );
        assert_eq!(fs::read(keep).unwrap(), b"must survive a refused wipe");
    }
}

#[tokio::test]
async fn panic_and_duress_do_not_read_corrupt_or_unreadable_activity() {
    for unreadable in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let app = password_account(directory.path(), "right");
        store(
            directory.path(),
            StoredDeadhand {
                panic_shortcut: Some("Control+Alt+KeyP".to_owned()),
                duress: Some(verifier("duress")),
                inactivity_days: Some(3),
                last_unlocked_ms: T0,
            },
        );
        let activity = directory.path().join(ACTIVITY_FILE);
        if unreadable {
            fs::create_dir(&activity).unwrap();
        } else {
            fs::write(&activity, b"corrupt activity").unwrap();
        }
        let view = app.deadhand_settings().unwrap();
        assert_eq!(view.panic_shortcut(), Some("Control+Alt+KeyP"));
        assert_eq!(view.last_unlocked_ms(), Some(T0));
        // A view fallback must never authorize an inactivity wipe from stale settings.
        assert!(!app.deadhand_inactivity_due(T0 + 100 * DAY_MS));
        assert!(!app.deadhand_inactivity_due(T0 + 101 * DAY_MS));
        assert!(!armed(directory.path()));
        assert!(duress_matches(directory.path(), &password("duress")));
        assert!(!duress_matches(directory.path(), &password("wrong")));
        app.confirm_deadhand_wipe(password("right"), T0 + 1)
            .await
            .unwrap();
        assert!(matches!(
            app.unlock_app_password(password("duress"), T0 + 2)
                .await
                .unwrap(),
            AppPasswordEntry::Duress
        ));
        assert!(app.app_password_status().unwrap().keys_sealed());
        assert!(!directory.path().join(WIPE_MARKER_FILE).exists());
        assert_eq!(
            app.unlock_app_password(password("right"), T0 + 600_000)
                .await
                .unwrap(),
            AppPasswordEntry::Unlocked
        );
        assert!(!activity.is_dir());
        assert_eq!(
            app.deadhand_settings().unwrap().last_unlocked_ms(),
            Some(T0 + 600_000)
        );
    }
}

#[test]
fn an_empty_activity_staging_directory_is_repaired_before_writing() {
    let directory = tempfile::tempdir().unwrap();
    fs::create_dir(directory.path().join(STAGED_ACTIVITY_FILE)).unwrap();
    store_activity(directory.path(), T0).unwrap();
    assert_eq!(load_activity(directory.path()).unwrap(), Some(T0));
}

#[test]
fn activity_write_retries_are_bounded_and_preserve_the_last_error() {
    let mut attempts = 0;
    let result = retry_activity_write(|| {
        attempts += 1;
        Err(io_error(
            "injected activity write",
            Path::new("activity"),
            std::io::Error::new(ErrorKind::PermissionDenied, attempts.to_string()),
        ))
    });
    assert_eq!(attempts, ACTIVITY_WRITE_ATTEMPTS);
    assert!(matches!(result, Err(DeadhandError::Io { source, .. })
        if source.to_string() == ACTIVITY_WRITE_ATTEMPTS.to_string()));
}

#[cfg(windows)]
#[test]
fn a_transient_windows_write_lock_is_retried_without_refusing_activity() {
    use std::os::windows::fs::OpenOptionsExt;
    let directory = tempfile::tempdir().unwrap();
    let staged = directory.path().join(STAGED_ACTIVITY_FILE);
    let guard = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(staged)
        .unwrap();
    let (failed, wait_for_failure) = std::sync::mpsc::channel();
    let (released, wait_for_release) = std::sync::mpsc::channel();
    let release = std::thread::spawn(move || {
        wait_for_failure.recv().unwrap();
        drop(guard);
        released.send(()).unwrap();
    });
    let mut attempts = 0;
    let result = retry_activity_write(|| {
        attempts += 1;
        let result = store_activity_once(directory.path(), T0);
        if attempts == 1 {
            assert!(
                result.is_err(),
                "the first write must encounter the real lock"
            );
            failed.send(()).unwrap();
            wait_for_release.recv().unwrap();
        }
        result
    });
    release.join().unwrap();
    result.unwrap();
    assert_eq!(attempts, 2);
    assert_eq!(load_activity(directory.path()).unwrap(), Some(T0));
}

#[tokio::test]
async fn damaged_metadata_unlocks_and_never_arms_from_the_old_deadline_across_restart() {
    for fault in [
        "settings corrupt",
        "activity corrupt",
        "settings unreadable",
    ] {
        let directory = tempfile::tempdir().unwrap();
        let app = password_account(directory.path(), "right");
        store(
            directory.path(),
            StoredDeadhand {
                inactivity_days: Some(3),
                last_unlocked_ms: T0,
                ..Default::default()
            },
        );
        let settings = directory.path().join(SETTINGS_FILE);
        let saved = fs::read(&settings).unwrap();
        match fault {
            "settings corrupt" => fs::write(&settings, b"junk settings").unwrap(),
            "activity corrupt" => {
                fs::create_dir(directory.path().join(STAGED_SETTINGS_FILE)).unwrap();
                fs::write(directory.path().join(ACTIVITY_FILE), b"junk activity").unwrap();
            }
            _ => {
                fs::remove_file(&settings).unwrap();
                fs::create_dir(&settings).unwrap();
            }
        }
        let activity = T0 + 5 * DAY_MS / 2;
        assert_eq!(
            app.unlock_app_password(password("right"), activity)
                .await
                .unwrap(),
            AppPasswordEntry::Unlocked
        );
        drop(app); // No status read, flush or retry before the crash-style restart.
        if fault == "settings unreadable" {
            fs::remove_dir(&settings).unwrap();
            fs::write(&settings, saved).unwrap();
        }
        for now in [T0 + 3 * DAY_MS, T0 + 4 * DAY_MS] {
            assert_eq!(
                deadhand_start(directory.path(), now, &[], None)
                    .await
                    .unwrap(),
                DeadhandStart::Continue
            );
            assert!(!armed(directory.path()), "{fault}");
        }
        let app = HubApp::open(Some(directory.path())).unwrap();
        if fault == "settings corrupt" {
            assert_eq!(
                app.deadhand_settings().unwrap(),
                DeadhandSettings::default()
            );
        } else {
            assert_eq!(
                app.deadhand_settings().unwrap().last_unlocked_ms(),
                Some(activity)
            );
            assert!(!app.deadhand_inactivity_due(activity + 3 * DAY_MS));
            assert!(app.deadhand_inactivity_due(activity + 4 * DAY_MS));
        }
    }
}

#[tokio::test]
async fn a_nonempty_activity_directory_refuses_unlock_without_deleting_contents() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "right");
    store(
        directory.path(),
        StoredDeadhand {
            inactivity_days: Some(3),
            last_unlocked_ms: T0,
            ..Default::default()
        },
    );
    let target = directory.path().join(ACTIVITY_FILE);
    fs::create_dir(&target).unwrap();
    let keep = target.join("unexpected");
    fs::write(&keep, b"keep").unwrap();
    assert!(matches!(
        app.unlock_app_password(password("right"), T0 + DAY_MS)
            .await,
        Err(AppPasswordError::ActivityNotSaved)
    ));
    assert!(app.app_password_status().unwrap().keys_sealed());
    assert_eq!(fs::read(keep).unwrap(), b"keep");
    assert_eq!(
        load_settings_file(directory.path())
            .unwrap()
            .last_unlocked_ms,
        T0
    );
}

#[test]
fn pending_activity_repairs_a_corrupt_record_in_the_view_and_final_flush() {
    for flush in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        store(
            directory.path(),
            StoredDeadhand {
                inactivity_days: Some(3),
                last_unlocked_ms: T0,
                ..Default::default()
            },
        );
        let activity = T0 + 5 * DAY_MS / 2;
        *app.app_password.deadhand_pending_activity.lock().unwrap() = Some(activity);
        fs::write(directory.path().join(ACTIVITY_FILE), b"junk activity").unwrap();
        if flush {
            app.flush_deadhand_activity().unwrap();
        } else {
            assert_eq!(
                app.deadhand_settings().unwrap().last_unlocked_ms(),
                Some(activity)
            );
        }
        assert_eq!(
            load_settings_file(directory.path())
                .unwrap()
                .last_unlocked_ms,
            activity
        );
        assert!(!app.deadhand_inactivity_due(T0 + 4 * DAY_MS));
        assert!(!armed(directory.path()));
    }
}

#[tokio::test]
async fn corrupt_settings_reset_requires_the_password_and_enabling_still_requires_proof() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "right");
    let settings = directory.path().join(SETTINGS_FILE);
    fs::write(&settings, b"junk settings").unwrap();
    assert_eq!(
        app.deadhand_settings().unwrap(),
        DeadhandSettings::default()
    );
    assert_eq!(fs::read(&settings).unwrap(), b"junk settings");
    assert!(matches!(
        app.set_deadhand_panic(password("wrong"), None, None, T0)
            .await,
        Err(DeadhandError::Password(AppPasswordError::Wrong { .. }))
    ));
    assert_eq!(fs::read(&settings).unwrap(), b"junk settings");
    assert!(matches!(
        app.set_deadhand_panic(
            password("right"),
            Some("Control+Alt+KeyP".into()),
            None,
            T0 + 600_000
        )
        .await,
        Err(DeadhandError::RecoveryProofRequired)
    ));
    assert!(matches!(
        app.set_deadhand_duress(
            password("right"),
            Some(password("duress")),
            None,
            T0 + 600_000
        )
        .await,
        Err(DeadhandError::RecoveryProofRequired)
    ));
    assert!(matches!(
        app.set_deadhand_inactivity(password("right"), Some(3), None, T0 + 600_000)
            .await,
        Err(DeadhandError::RecoveryProofRequired)
    ));
    assert_eq!(fs::read(&settings).unwrap(), b"junk settings");
    for trigger in ["panic", "duress", "inactivity"] {
        fs::write(&settings, b"junk settings").unwrap();
        let reset = match trigger {
            "panic" => {
                app.set_deadhand_panic(password("right"), None, None, T0 + 600_000)
                    .await
            }
            "duress" => {
                app.set_deadhand_duress(password("right"), None, None, T0 + 600_000)
                    .await
            }
            _ => {
                app.set_deadhand_inactivity(password("right"), None, None, T0 + 600_000)
                    .await
            }
        }
        .unwrap();
        assert_eq!(reset, DeadhandSettings::default());
        assert!(!settings.exists());
    }
}

/// T3: the mobile build's old root loses only the literal, app-created store entries; a
/// look-alike, an unrelated file and a link (with the file it names) stay.
#[test]
fn the_old_mobile_root_loses_only_known_store_entries() {
    let root = tempfile::tempdir().unwrap();
    let old = root.path().join("app");
    let store = old.join("files").join("yappers");
    fs::create_dir_all(&store).unwrap();
    fs::create_dir_all(old.join("vault")).unwrap();
    fs::write(old.join("vault").join("aa01.root.vault"), b"vault").unwrap();
    fs::write(old.join("vault").join("aa01.root.vault.tmp"), b"stage").unwrap();
    fs::write(old.join("vault").join("notes.txt"), b"keep").unwrap();
    fs::write(old.join("hub.redb"), b"db").unwrap();
    fs::write(old.join("identity.current"), b"id").unwrap();
    fs::write(old.join("deadhand.bin"), b"settings").unwrap();
    fs::write(old.join("deadhand.activity"), b"activity").unwrap();
    fs::create_dir_all(old.join("content-blobs")).unwrap();
    fs::write(old.join("content-blobs").join("blobs.db"), b"blobs").unwrap();
    fs::create_dir_all(old.join("logs")).unwrap();
    fs::write(old.join("logs").join("app.log"), b"log").unwrap();
    fs::write(old.join("logs").join("app.1.log"), b"older").unwrap();
    fs::write(old.join("keep.txt"), b"not ours").unwrap();
    fs::create_dir_all(old.join("unrelated")).unwrap();
    fs::write(old.join("unrelated").join("file"), b"keep").unwrap();

    remove_old_mobile_store(&store).unwrap();

    for gone in [
        "vault/aa01.root.vault",
        "vault/aa01.root.vault.tmp",
        "hub.redb",
        "identity.current",
        "deadhand.bin",
        "deadhand.activity",
        "content-blobs/blobs.db",
        "logs/app.log",
        "logs/app.1.log",
    ] {
        assert!(!old.join(gone).exists(), "{gone} should be gone");
    }
    assert!(old.join("vault/notes.txt").exists());
    assert!(old.join("keep.txt").exists());
    assert!(old.join("unrelated/file").exists());
    assert!(store.exists(), "the live store is never a target");
}

/// T3: a link at an old-root name is left as a link; its target is never followed or deleted.
#[cfg(unix)]
#[test]
fn the_old_mobile_root_never_follows_links() {
    let root = tempfile::tempdir().unwrap();
    let old = root.path().join("app");
    let store = old.join("yappers");
    fs::create_dir_all(&store).unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("hub.redb");
    fs::write(&target, b"outside").unwrap();
    std::os::unix::fs::symlink(&target, old.join("hub.redb")).unwrap();

    remove_old_mobile_store(&store).unwrap();

    assert_eq!(fs::read(&target).unwrap(), b"outside");
    assert!(
        fs::symlink_metadata(old.join("hub.redb"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// D9b/S7: once the keys are gone, an entry the wipe cannot delete never dead-ends every later
/// start as unfinished: the wipe finishes, keeps an incomplete marker, and the next start retries.
/// A handle that refuses share-delete keeps the file undeletable while the wipe runs.
#[cfg(windows)]
#[tokio::test]
async fn a_wipe_finishes_past_an_entry_it_cannot_delete_once_the_keys_are_gone() {
    use std::os::windows::fs::OpenOptionsExt;

    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("yappers");
    fs::create_dir_all(&data_dir).unwrap();
    write_wipe_marker(&data_dir).unwrap();
    let stuck = data_dir.join("stuck.txt");
    fs::write(&stuck, b"cannot delete me").unwrap();
    // No FILE_SHARE_DELETE: DeleteFile fails while this handle is open.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&stuck)
        .unwrap();

    assert_eq!(
        deadhand_start(&data_dir, T0, &[], None).await.unwrap(),
        DeadhandStart::FinishedWipe
    );
    assert!(!data_dir.join(WIPE_MARKER_FILE).exists());
    assert!(data_dir.join(WIPE_INCOMPLETE_FILE).exists());
    assert!(stuck.exists(), "the entry that could not be deleted stays");
    drop(held);

    assert_eq!(
        deadhand_start(&data_dir, T0, &[], None).await.unwrap(),
        DeadhandStart::FinishedWipe
    );
    assert!(!data_dir.join(WIPE_INCOMPLETE_FILE).exists());
    assert!(entries(&data_dir).is_empty());
}

/// S7: a `hub.redb` the first wipe pass could not delete is moved among the leftovers and deleted
/// at the next start, so the app starts empty instead of opening data whose keys are gone.
#[cfg(windows)]
#[tokio::test]
async fn an_incomplete_wipe_retries_a_locked_store_at_the_next_start_and_starts_empty() {
    use std::os::windows::fs::OpenOptionsExt;

    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("yappers");
    fs::create_dir_all(&data_dir).unwrap();
    fs::write(data_dir.join("hub.redb"), b"old store").unwrap();
    // No FILE_SHARE_DELETE: neither DeleteFile nor a rename may move it.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(data_dir.join("hub.redb"))
        .unwrap();
    write_wipe_marker(&data_dir).unwrap();

    assert_eq!(
        deadhand_start(&data_dir, T0, &[], None).await.unwrap(),
        DeadhandStart::FinishedWipe
    );
    assert!(data_dir.join("hub.redb").exists());
    assert!(data_dir.join(WIPE_INCOMPLETE_FILE).exists());
    assert!(!data_dir.join(WIPE_MARKER_FILE).exists());
    drop(held);

    assert_eq!(
        deadhand_start(&data_dir, T0, &[], None).await.unwrap(),
        DeadhandStart::FinishedWipe
    );
    assert!(!data_dir.join("hub.redb").exists());
    assert!(!data_dir.join(WIPE_INCOMPLETE_FILE).exists());
    assert!(entries(&data_dir).is_empty());
    let app = HubApp::open(Some(&data_dir)).unwrap();
    assert!(app.store().local_identity().unwrap().is_none());
}

/// F3: a settings change writes and retries its files as store work, never on
/// the runtime worker that ran the change's only await.
#[test]
fn a_deadhand_change_writes_as_store_work() {
    let source = include_str!("../deadhand.rs");
    let start = source
        .find("async fn store_deadhand_change")
        .expect("the change function");
    let end = source[start..]
        .find("async fn verify_recovery_proof")
        .map(|offset| start + offset)
        .expect("the next function");
    assert!(source[start..end].contains("run_store_work("));
}

/// S7: the incomplete marker clears once the leftovers delete.
#[tokio::test]
async fn an_incomplete_wipe_marker_clears_once_the_leftover_is_gone() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory
            .path()
            .join(format!("{WIPE_LEFTOVER_PREFIX}hub.redb")),
        b"old store",
    )
    .unwrap();
    write_wipe_incomplete(directory.path()).unwrap();

    assert_eq!(
        deadhand_start(directory.path(), T0, &[], None)
            .await
            .unwrap(),
        DeadhandStart::FinishedWipe
    );
    assert!(!directory.path().join(WIPE_INCOMPLETE_FILE).exists());
    assert!(entries(directory.path()).is_empty());
}
