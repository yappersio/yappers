use std::fmt::Debug;

use hub_net::EndpointMode;

use super::*;
use crate::command_error::CommandError;
use crate::network::DesktopNetworkConfig;
use crate::state::{AppUnlock, StartupAccount};

const PASSWORD: &str = "app password";
const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

fn assert_refused<T: Debug>(result: Result<T, DesktopStateError>, kind: DeadhandErrorKind) {
    match result {
        Err(DesktopStateError::AppLock(AppLockErrorKind::Deadhand(actual))) if actual == kind => {}
        other => panic!("expected {kind:?}, got {other:?}"),
    }
}

fn code(error: DesktopStateError) -> serde_json::Value {
    serde_json::to_value(CommandError::from(error)).unwrap()["code"].clone()
}

async fn password_state(directory: &Path) -> DesktopState {
    let state = DesktopState::open(Some(directory)).unwrap();
    state
        .create_account_with_password(Some(PASSWORD.to_owned()))
        .await
        .unwrap();
    state
}

/// Three words of the account's recovery phrase, from this device's root
/// vault, as the settings screen would ask for them.
async fn words_proof(state: &DesktopState) -> DeadhandProofInput {
    // An account created with an app password seals both vaults with it: the platform unlock
    // cannot open the root, so the helper uses the password the test knows (SEC-2).
    let root = match state.app.unlock_local_root_platform_user().await {
        Ok(root) => root,
        Err(hub_app::LocalRootUnlockError::AppPasswordRequired) => state
            .app
            .unlock_local_root_with_password(
                hub_crypto::VaultPassword::new(PASSWORD),
                hub_core::time::unix_now_ms_saturating(),
            )
            .await
            .unwrap(),
        Err(error) => panic!("root unlock failed: {error:?}"),
    };
    let phrase = root.backup_words();
    root.lock();
    let words = phrase.split_whitespace().collect::<Vec<_>>();
    DeadhandProofInput::Words {
        positions: [0, 5, 11],
        words: [
            words[0].to_owned(),
            words[5].to_owned(),
            words[11].to_owned(),
        ],
    }
}

/// Reopens `directory` as a new process start does, with the network off.
async fn restart(directory: &Path) -> DesktopState {
    DesktopState::open_runtime_with_options(
        Some(directory),
        true,
        EndpointMode::LocalOnly,
        Default::default(),
    )
    .await
    .unwrap()
}

fn assert_fresh_install(state: &DesktopState) {
    assert!(state.deadhand_wiped_at_start());
    assert!(matches!(
        *state.account.lock().unwrap(),
        StartupAccount::Uninitialized
    ));
    let lock = serde_json::to_value(state.app_lock_status().unwrap()).unwrap();
    assert_eq!(lock["passwordSet"], false);
    assert_eq!(lock["locked"], false);
    let deadhand = state.deadhand_status().unwrap();
    assert!(!deadhand.available && deadhand.panic_shortcut.is_none() && !deadhand.duress_set);
}

#[tokio::test]
async fn corrupt_settings_can_be_reset_and_reenabled_from_the_password_checked_screen() {
    let directory = tempfile::tempdir().unwrap();
    let state = password_state(directory.path()).await;
    let path = directory.path().join("deadhand.bin");
    std::fs::write(&path, b"junk settings").unwrap();
    let view = state.deadhand_status().unwrap();
    assert!(view.available && view.recovery_words_available);
    assert!(view.panic_shortcut.is_none() && view.inactivity_days.is_none());
    let reset = state
        .deadhand_set_inactivity(PASSWORD.to_owned(), None, None)
        .await
        .unwrap();
    assert!(reset.inactivity_days.is_none());
    assert!(!path.exists());
    std::fs::write(&path, b"junk settings").unwrap();
    assert_refused(
        state
            .deadhand_set_inactivity(PASSWORD.to_owned(), Some(3), None)
            .await,
        DeadhandErrorKind::RecoveryProofRequired,
    );
    let proof = words_proof(&state).await;
    let enabled = state
        .deadhand_set_inactivity(PASSWORD.to_owned(), Some(3), Some(proof))
        .await
        .unwrap();
    assert_eq!(enabled.inactivity_days, Some(3));
    assert!(enabled.seq > view.seq);
}

#[tokio::test]
async fn panic_status_survives_broken_activity_and_unlock_moves_its_sequence() {
    let directory = tempfile::tempdir().unwrap();
    let state = password_state(directory.path()).await;
    let proof = words_proof(&state).await;
    state
        .deadhand_set_panic(
            PASSWORD.to_owned(),
            Some("Control+Alt+KeyP".to_owned()),
            Some(proof),
        )
        .await
        .unwrap();
    let proof = words_proof(&state).await;
    state
        .deadhand_set_inactivity(PASSWORD.to_owned(), Some(3), Some(proof))
        .await
        .unwrap();
    state.app_lock().unwrap();
    std::fs::write(directory.path().join("deadhand.activity"), b"junk activity").unwrap();
    let before = state.deadhand_status().unwrap();
    assert_eq!(before.panic_shortcut.as_deref(), Some("Control+Alt+KeyP"));
    assert!(matches!(
        state.app_unlock(PASSWORD.to_owned()).await.unwrap(),
        AppUnlock::Unlocked { .. }
    ));
    let after = state.deadhand_status().unwrap();
    assert!(after.seq > before.seq);
    assert_eq!(after.panic_shortcut, before.panic_shortcut);
    assert!(after.last_unlocked_at_ms >= before.last_unlocked_at_ms);
}

#[tokio::test]
async fn the_status_follows_the_app_password_and_every_change_moves_it_on() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let before = state.deadhand_status().unwrap();
    assert!(!before.available && !before.recovery_words_available);

    state
        .create_account_with_password(Some(PASSWORD.to_owned()))
        .await
        .unwrap();
    let ready = state.deadhand_status().unwrap();
    assert!(ready.available && ready.recovery_words_available);
    assert_eq!(
        serde_json::to_value(&ready).unwrap(),
        serde_json::json!({
            "available": true,
            "panicShortcut": null,
            "duressSet": false,
            "inactivityDays": null,
            "lastUnlockedAtMs": null,
            "wipeDueAtMs": null,
            "recoveryWordsAvailable": true,
            "seq": ready.seq,
        })
    );

    let proof = words_proof(&state).await;
    let timer = state
        .deadhand_set_inactivity(PASSWORD.to_owned(), Some(7), Some(proof))
        .await
        .unwrap();
    assert!(timer.seq > ready.seq);
    assert_eq!(timer.inactivity_days, Some(7));
    let last = timer.last_unlocked_at_ms.unwrap();
    assert_eq!(
        timer.wipe_due_at_ms,
        Some(last + 8 * DAY_MS),
        "7 days and the grace"
    );
}

#[tokio::test]
async fn turning_a_trigger_on_needs_the_app_unlocked_the_password_and_a_proof() {
    let directory = tempfile::tempdir().unwrap();
    let state = password_state(directory.path()).await;
    let shortcut = Some("Control+Alt+KeyP".to_owned());

    assert_refused(
        state
            .deadhand_set_panic(PASSWORD.to_owned(), Some("KeyP".to_owned()), None)
            .await,
        DeadhandErrorKind::ShortcutInvalid,
    );
    assert_refused(
        state
            .deadhand_set_inactivity(PASSWORD.to_owned(), Some(10), None)
            .await,
        DeadhandErrorKind::PeriodInvalid,
    );
    assert_refused(
        state
            .deadhand_set_panic(PASSWORD.to_owned(), shortcut.clone(), None)
            .await,
        DeadhandErrorKind::RecoveryProofRequired,
    );
    assert_refused(
        state
            .deadhand_set_panic(
                PASSWORD.to_owned(),
                shortcut.clone(),
                Some(DeadhandProofInput::OtherDevice),
            )
            .await,
        DeadhandErrorKind::NoOtherDevice,
    );
    let out_of_phrase = DeadhandProofInput::Words {
        positions: [0, 5, 30],
        words: ["a".to_owned(), "b".to_owned(), "c".to_owned()],
    };
    assert_refused(
        state
            .deadhand_set_panic(PASSWORD.to_owned(), shortcut.clone(), Some(out_of_phrase))
            .await,
        DeadhandErrorKind::RecoveryWordsWrong,
    );

    state.app_lock().unwrap();
    let proof = words_proof(&state).await;
    let locked = state
        .deadhand_set_panic(PASSWORD.to_owned(), shortcut.clone(), Some(proof))
        .await;
    assert!(matches!(
        locked,
        Err(DesktopStateError::AppLock(AppLockErrorKind::Locked))
    ));
    let AppUnlock::Unlocked { .. } = state.app_unlock(PASSWORD.to_owned()).await.unwrap() else {
        panic!("the app password must unlock");
    };
    let wrong = state
        .deadhand_set_panic("not it".to_owned(), shortcut.clone(), None)
        .await;
    assert!(matches!(
        wrong,
        Err(DesktopStateError::AppLock(AppLockErrorKind::Wrong { .. }))
    ));

    let proof = words_proof(&state).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let panic = state
        .deadhand_set_panic(PASSWORD.to_owned(), shortcut, Some(proof))
        .await
        .unwrap();
    assert_eq!(panic.panic_shortcut.as_deref(), Some("Control+Alt+KeyP"));
    // Changing an armed trigger, or turning it off, needs no proof.
    let changed = state
        .deadhand_set_panic(PASSWORD.to_owned(), Some("Super+F9".to_owned()), None)
        .await
        .unwrap();
    assert_eq!(changed.panic_shortcut.as_deref(), Some("Super+F9"));
    let off = state
        .deadhand_set_panic(PASSWORD.to_owned(), None, None)
        .await
        .unwrap();
    assert!(off.panic_shortcut.is_none() && off.seq > changed.seq);
}

#[tokio::test]
async fn the_duress_password_cannot_be_the_app_password_either_way() {
    let directory = tempfile::tempdir().unwrap();
    let state = password_state(directory.path()).await;
    let proof = words_proof(&state).await;
    let same = state
        .deadhand_set_duress(PASSWORD.to_owned(), Some(PASSWORD.to_owned()), Some(proof))
        .await
        .unwrap_err();
    assert_eq!(code(same), "deadhand_duress_same_as_password");

    let proof = words_proof(&state).await;
    state
        .deadhand_set_duress(PASSWORD.to_owned(), Some("duress".to_owned()), Some(proof))
        .await
        .unwrap();
    let changed = state
        .app_password_set(Some(PASSWORD.to_owned()), "duress".to_owned())
        .await
        .unwrap_err();
    assert_eq!(code(changed), "app_password_same_as_duress");
}

#[tokio::test]
async fn the_duress_password_at_the_lock_screen_wipes_and_the_app_starts_fresh() {
    let directory = tempfile::tempdir().unwrap();
    let state = password_state(directory.path()).await;
    let proof = words_proof(&state).await;
    state
        .deadhand_set_duress(PASSWORD.to_owned(), Some("duress".to_owned()), Some(proof))
        .await
        .unwrap();
    state.app_lock().unwrap();

    let AppUnlock::Duress = state.app_unlock("duress".to_owned()).await.unwrap() else {
        panic!("the duress password must answer duress");
    };
    state.deadhand_wipe().await.unwrap();
    // The keys are gone at once, and the UI stays locked meanwhile.
    assert!(!directory.path().join("vault").exists());
    assert!(state.app.unlock_local_device_platform_user().await.is_err());
    // A second trigger meanwhile (a double press, the timer) is refused.
    assert_refused(state.deadhand_wipe().await, DeadhandErrorKind::Wiping);
    assert_refused(
        state.deadhand_confirm_panic(PASSWORD.to_owned()).await,
        DeadhandErrorKind::Wiping,
    );
    drop(state);

    let state = restart(directory.path()).await;
    assert_fresh_install(&state);
}

#[tokio::test]
async fn the_panic_prompt_wipes_only_with_a_right_password() {
    let directory = tempfile::tempdir().unwrap();
    let state = password_state(directory.path()).await;
    assert_refused(
        state.deadhand_confirm_panic(PASSWORD.to_owned()).await,
        DeadhandErrorKind::PanicOff,
    );
    let proof = words_proof(&state).await;
    state
        .deadhand_set_panic(
            PASSWORD.to_owned(),
            Some("Control+Shift+KeyL".to_owned()),
            Some(proof),
        )
        .await
        .unwrap();
    state.app_lock().unwrap();

    let wrong = state
        .deadhand_confirm_panic("not it".to_owned())
        .await
        .unwrap_err();
    let wrong = serde_json::to_value(CommandError::from(wrong)).unwrap();
    assert_eq!(wrong["code"], "app_password_wrong");
    assert!(wrong["retryAtMs"].is_u64());
    // A wrong entry closes the prompt and wipes nothing.
    assert!(directory.path().join("vault").exists());

    tokio::time::sleep(Duration::from_millis(300)).await;
    state
        .deadhand_confirm_panic(PASSWORD.to_owned())
        .await
        .unwrap();
    state.deadhand_wipe().await.unwrap();
    drop(state);
    let state = restart(directory.path()).await;
    assert_fresh_install(&state);
}

#[tokio::test]
async fn the_inactivity_timer_wipes_at_a_start_before_the_store_opens() {
    let directory = tempfile::tempdir().unwrap();
    let state = password_state(directory.path()).await;
    let proof = words_proof(&state).await;
    let timer = state
        .deadhand_set_inactivity(PASSWORD.to_owned(), Some(3), Some(proof))
        .await
        .unwrap();
    let due = timer.wipe_due_at_ms.unwrap();
    drop(state);

    assert!(
        !prepare_deadhand_start(Some(directory.path()), due - 1)
            .await
            .unwrap()
    );
    assert!(directory.path().join("vault").exists());
    // The start at `due - 1` armed the wipe; one a grace later wipes.
    assert!(
        prepare_deadhand_start(Some(directory.path()), due - 1 + DAY_MS)
            .await
            .unwrap()
    );
    let state = DesktopState::open(Some(directory.path())).unwrap();
    assert!(matches!(
        *state.account.lock().unwrap(),
        StartupAccount::Uninitialized
    ));
}

#[tokio::test]
async fn the_running_timer_wipes_only_while_locked_and_counts_from_the_presence() {
    let directory = tempfile::tempdir().unwrap();
    let state = password_state(directory.path()).await;
    let proof = words_proof(&state).await;
    let timer = state
        .deadhand_set_inactivity(PASSWORD.to_owned(), Some(3), Some(proof))
        .await
        .unwrap();
    let start = timer.last_unlocked_at_ms.unwrap();

    // Unlocked, a tick past the period wipes nothing: it records presence,
    // at most hourly.
    assert_eq!(state.deadhand_tick(start + 4 * DAY_MS), DeadhandTick::Idle);
    let present = state.deadhand_status().unwrap();
    assert_eq!(present.last_unlocked_at_ms, Some(start + 4 * DAY_MS));
    assert_eq!(
        state.deadhand_tick(start + 4 * DAY_MS + 60_000),
        DeadhandTick::Idle
    );
    assert_eq!(
        state.deadhand_status().unwrap().last_unlocked_at_ms,
        Some(start + 4 * DAY_MS)
    );

    // Locked, it wipes once the period since the last presence passed.
    state.app_lock().unwrap();
    let locked_at = state
        .deadhand_status()
        .unwrap()
        .last_unlocked_at_ms
        .unwrap();
    assert_eq!(
        state.deadhand_tick(locked_at + 3 * DAY_MS - 1),
        DeadhandTick::Idle
    );
    // The first tick past the period arms the wipe.
    assert_eq!(
        state.deadhand_tick(locked_at + 3 * DAY_MS),
        DeadhandTick::Idle
    );
    // CLK-A7: within one run the grace passes on the monotonic clock only, so a wall clock a
    // grace ahead alone never wipes (hub-app's deadhand tests drive the monotonic clock and
    // show the running wipe a real grace later, suspended days included).
    assert_eq!(
        state.deadhand_tick(locked_at + 4 * DAY_MS),
        DeadhandTick::Idle
    );
    // Between runs the wall clock counts: the next start a grace past the arming wipes.
    drop(state);
    assert!(
        prepare_deadhand_start(Some(directory.path()), locked_at + 5 * DAY_MS)
            .await
            .unwrap()
    );
    let state = DesktopState::open(Some(directory.path())).unwrap();
    assert!(matches!(
        *state.account.lock().unwrap(),
        StartupAccount::Uninitialized
    ));
}

#[tokio::test]
async fn removing_the_app_password_turns_every_trigger_off() {
    let directory = tempfile::tempdir().unwrap();
    let state = password_state(directory.path()).await;
    let proof = words_proof(&state).await;
    let armed = state
        .deadhand_set_duress(PASSWORD.to_owned(), Some("duress".to_owned()), Some(proof))
        .await
        .unwrap();
    assert!(armed.duress_set);
    state
        .app_password_remove(PASSWORD.to_owned())
        .await
        .unwrap();
    let off = state.deadhand_status().unwrap();
    assert!(!off.available && !off.duress_set && off.seq > armed.seq);
    // Without a password there is no duress entry either.
    assert!(matches!(
        state.app_unlock("duress".to_owned()).await,
        Err(DesktopStateError::AppLock(AppLockErrorKind::NotSet))
    ));
}

#[tokio::test]
async fn a_wipe_ends_the_running_network() {
    let directory = tempfile::tempdir().unwrap();
    let config = DesktopNetworkConfig::local();
    let state = DesktopState::open_with_network(Some(directory.path()), Some(config)).unwrap();
    state
        .create_account_with_password(Some(PASSWORD.to_owned()))
        .await
        .unwrap();
    state.start_network().await;
    assert!(state.network.lock().await.is_running());

    state.deadhand_wipe().await.unwrap();
    assert!(!state.network.lock().await.is_running());
    assert!(!directory.path().join("vault").exists());
}

#[test]
fn a_panic_shortcut_needs_modifiers_and_one_key() {
    for valid in [
        "Control+Alt+KeyP",
        "Super+F12",
        "Control+Shift+Digit0",
        "Alt+Space",
    ] {
        assert!(validate_panic_shortcut(valid).is_ok(), "{valid}");
    }
    for invalid in [
        "",
        "KeyP",
        "Control+",
        "+KeyP",
        "Control+Control+KeyP",
        "Control+Alt",
        "Hyper+KeyP",
        "Control+Key P",
        "Control+Alt+Shift+Super+KeyPKeyPKeyPKeyPKeyPKeyPKeyPKeyPKeyP",
    ] {
        assert_refused(
            validate_panic_shortcut(invalid),
            DeadhandErrorKind::ShortcutInvalid,
        );
    }
}

#[test]
fn a_recovery_proof_reads_as_the_bridge_sends_it() {
    let other: DeadhandProofInput =
        serde_json::from_value(serde_json::json!({ "kind": "otherDevice" })).unwrap();
    assert!(matches!(other, DeadhandProofInput::OtherDevice));
    let words: DeadhandProofInput = serde_json::from_value(serde_json::json!({
        "kind": "words",
        "positions": [2, 6, 11],
        "words": ["one", "two", "three"],
    }))
    .unwrap();
    assert!(matches!(
        &words,
        DeadhandProofInput::Words { positions, .. } if *positions == [2, 6, 11]
    ));
    assert!(words.validate().is_ok());
    for refused in [
        serde_json::json!({ "kind": "words", "positions": [2, 6], "words": ["a", "b"] }),
        serde_json::json!({ "kind": "device" }),
    ] {
        assert!(serde_json::from_value::<DeadhandProofInput>(refused).is_err());
    }
    let empty_word = DeadhandProofInput::Words {
        positions: [0, 1, 2],
        words: ["a".to_owned(), " ".to_owned(), "c".to_owned()],
    };
    assert_refused(empty_word.validate(), DeadhandErrorKind::RecoveryWordsWrong);
}

#[test]
fn every_deadhand_refusal_has_its_own_code() {
    let kinds = [
        DeadhandErrorKind::RecoveryProofRequired,
        DeadhandErrorKind::RecoveryWordsWrong,
        DeadhandErrorKind::RecoveryWordsUnavailable,
        DeadhandErrorKind::NoOtherDevice,
        DeadhandErrorKind::DuressSameAsPassword,
        DeadhandErrorKind::ShortcutInvalid,
        DeadhandErrorKind::PeriodInvalid,
        DeadhandErrorKind::PanicOff,
        DeadhandErrorKind::Wiping,
        DeadhandErrorKind::Failed,
    ];
    let codes = kinds
        .iter()
        .map(|kind| code(deadhand_refusal(*kind)))
        .collect::<Vec<_>>();
    for (index, code) in codes.iter().enumerate() {
        assert!(
            code.as_str()
                .is_some_and(|code| code.starts_with("deadhand_"))
        );
        assert!(!codes[..index].contains(code), "{code} twice");
    }
}

/// Code review P5 #7: the inactivity timer sleeps to its next deadline, at most an hour and at
/// least a minute, and only waits for a change while it is off or there is no account.
#[test]
fn the_inactivity_timer_sleeps_until_its_next_deadline() {
    use super::{MAX_DEADHAND_WAIT, MIN_DEADHAND_WAIT, PRESENCE_INTERVAL_MS, next_deadhand_wait};
    use std::time::Duration;
    let now = 10 * PRESENCE_INTERVAL_MS;
    assert_eq!(next_deadhand_wait(now, Some(true), false, None, 0), None);
    assert_eq!(next_deadhand_wait(now, None, true, None, 0), None);
    assert_eq!(
        next_deadhand_wait(now, Some(false), true, None, now - 30 * 60 * 1_000),
        Some(Duration::from_secs(30 * 60))
    );
    assert_eq!(
        next_deadhand_wait(
            now,
            Some(true),
            true,
            Some(now + 5 * 24 * PRESENCE_INTERVAL_MS),
            0
        ),
        Some(MAX_DEADHAND_WAIT)
    );
    assert_eq!(
        next_deadhand_wait(now, Some(false), true, None, 0),
        Some(MIN_DEADHAND_WAIT),
        "a presence long due is looked at again after a minute, not in a busy loop"
    );
}

#[tokio::test]
async fn a_marker_write_failure_keeps_the_inactivity_owner_alive_for_a_bounded_retry() {
    let directory = tempfile::tempdir().unwrap();
    let state = password_state(directory.path()).await;
    let proof = words_proof(&state).await;
    state
        .deadhand_set_inactivity(PASSWORD.to_owned(), Some(3), Some(proof))
        .await
        .unwrap();
    state.app_lock().unwrap();
    let start = state
        .deadhand_status()
        .unwrap()
        .last_unlocked_at_ms
        .unwrap();
    assert_eq!(state.deadhand_tick(start + 3 * DAY_MS), DeadhandTick::Idle);
    // Armed. CLK-A7: the running timer answers Wipe only once a grace passed on the monotonic
    // clock (hub-app's deadhand tests), which a test cannot fast-forward here, so the owner's
    // step is handed that answer.
    let tick = DeadhandTick::Wipe;
    let marker = directory.path().join("deadhand.wipe");
    std::fs::create_dir(&marker).unwrap();
    let stop = crate::deadhand_commands::inactivity_timer_step(&state, tick, async {
        state.deadhand_wipe().await.map_err(Into::into)
    })
    .await;
    assert!(!stop, "a recoverable marker failure must not end the owner");
    assert!(
        tokio::time::timeout(Duration::ZERO, state.deadhand_woken().notified())
            .await
            .is_err(),
        "the failed wipe must not leave its own immediate retry wake"
    );
    assert!(!state.deadhand_wiping());
    assert!(directory.path().join("vault").exists());
    assert_eq!(
        next_deadhand_wait(
            start + 4 * DAY_MS,
            Some(true),
            true,
            Some(start + 4 * DAY_MS),
            start,
        ),
        Some(MIN_DEADHAND_WAIT)
    );
    std::fs::remove_dir(&marker).unwrap();
    // Reevaluate instead of blindly retrying an old wipe: a new presence defers it.
    state.record_deadhand_presence(start + 4 * DAY_MS);
    assert_eq!(state.deadhand_tick(start + 4 * DAY_MS), DeadhandTick::Idle);
    assert_eq!(
        state.deadhand_status().unwrap().wipe_due_at_ms,
        Some(start + 8 * DAY_MS)
    );
    assert_eq!(state.deadhand_tick(start + 7 * DAY_MS), DeadhandTick::Idle);
    assert!(
        crate::deadhand_commands::inactivity_timer_step(&state, DeadhandTick::Wipe, async {
            state.deadhand_wipe().await.map_err(Into::into)
        })
        .await,
        "an actual wipe owns shutdown"
    );
    // A begun wipe answers nothing more.
    assert_eq!(state.deadhand_tick(start + 9 * DAY_MS), DeadhandTick::Idle);
}

/// Round-1 leftover: the locked owner's own tick answers Wipe within one run once the period
/// and a grace more passed on the monotonic clock (driven through hub-app's `test-hooks` clock,
/// not handed to the step as above), and the owner's step then wipes.
#[tokio::test]
async fn a_real_wipe_tick_within_one_run_wipes() {
    let directory = tempfile::tempdir().unwrap();
    let state = password_state(directory.path()).await;
    let proof = words_proof(&state).await;
    state
        .deadhand_set_inactivity(PASSWORD.to_owned(), Some(3), Some(proof))
        .await
        .unwrap();
    state.app_lock().unwrap();
    let start = state
        .deadhand_status()
        .unwrap()
        .last_unlocked_at_ms
        .unwrap();
    let ticks = |monotonic_ms: u64, wall_ms: u64| {
        hub_app::set_deadhand_test_monotonic_ms(Some(monotonic_ms));
        let tick = state.deadhand_tick(wall_ms);
        hub_app::set_deadhand_test_monotonic_ms(None);
        tick
    };
    assert_eq!(ticks(0, start + 60_000), DeadhandTick::Idle);
    assert_eq!(
        ticks(3 * DAY_MS, start + 3 * DAY_MS),
        DeadhandTick::Idle,
        "the period armed it; the grace runs"
    );
    let grace = hub_app::WIPE_GRACE_MS;
    assert_eq!(
        ticks(
            3 * DAY_MS + grace - 60_000,
            start + 3 * DAY_MS + grace - 60_000
        ),
        DeadhandTick::Idle,
        "not before a whole grace on the monotonic clock"
    );
    let tick = ticks(3 * DAY_MS + grace, start + 3 * DAY_MS + grace);
    assert_eq!(tick, DeadhandTick::Wipe);
    assert!(
        crate::deadhand_commands::inactivity_timer_step(&state, tick, async {
            state.deadhand_wipe().await.map_err(Into::into)
        })
        .await,
        "an actual wipe owns shutdown"
    );
}

#[tokio::test]
async fn the_unlocked_owner_heals_a_saved_forward_clock_excursion_on_its_next_tick() {
    let directory = tempfile::tempdir().unwrap();
    let state = password_state(directory.path()).await;
    let proof = words_proof(&state).await;
    let timer = state
        .deadhand_set_inactivity(PASSWORD.to_owned(), Some(3), Some(proof))
        .await
        .unwrap();
    let start = timer.last_unlocked_at_ms.unwrap();
    assert_eq!(
        state.deadhand_tick(start + 300 * DAY_MS),
        DeadhandTick::Idle
    );
    assert_eq!(
        state.deadhand_status().unwrap().last_unlocked_at_ms,
        Some(start + 300 * DAY_MS)
    );
    let corrected = start + PRESENCE_INTERVAL_MS;
    assert_eq!(state.deadhand_tick(corrected), DeadhandTick::Idle);
    let settings = state.deadhand_status().unwrap();
    assert_eq!(settings.last_unlocked_at_ms, Some(corrected));
    assert_eq!(settings.wipe_due_at_ms, Some(corrected + 4 * DAY_MS));
}

/// Turns the inactivity timer on, then makes the activity record unwritable: a non-empty
/// directory stands where it goes. Returns the directory and when the timer was turned on.
async fn timer_with_unwritable_activity(
    directory: &Path,
) -> (DesktopState, u64, std::path::PathBuf) {
    let state = password_state(directory).await;
    let proof = words_proof(&state).await;
    let start = state
        .deadhand_set_inactivity(PASSWORD.to_owned(), Some(3), Some(proof))
        .await
        .unwrap()
        .last_unlocked_at_ms
        .unwrap();
    let blocked = directory.join("deadhand.activity");
    if blocked.is_file() {
        std::fs::remove_file(&blocked).unwrap();
    }
    std::fs::create_dir(&blocked).unwrap();
    std::fs::write(blocked.join("keep"), b"x").unwrap();
    (state, start, blocked)
}

/// M20: a presence that could not be written is looked at again after the shortest wait, not
/// after the hour a recorded one waits; once written it is the one the timer counts from.
#[tokio::test]
async fn a_presence_that_could_not_be_written_is_retried_after_a_minute() {
    let directory = tempfile::tempdir().unwrap();
    let (state, start, blocked) = timer_with_unwritable_activity(directory.path()).await;
    let now = start + PRESENCE_INTERVAL_MS;
    assert_eq!(state.deadhand_tick(now), DeadhandTick::Idle);
    let last = state.deadhand.last_presence_ms.load(Ordering::Acquire);
    assert_ne!(last, now, "an unwritten presence is not the last one");
    assert_eq!(
        next_deadhand_wait(now, Some(false), true, None, last),
        Some(MIN_DEADHAND_WAIT)
    );
    std::fs::remove_dir_all(&blocked).unwrap();
    let retry = now + MIN_DEADHAND_WAIT.as_millis() as u64;
    assert_eq!(state.deadhand_tick(retry), DeadhandTick::Idle);
    assert_eq!(
        state.deadhand.last_presence_ms.load(Ordering::Acquire),
        retry
    );
    assert_eq!(
        state.deadhand_status().unwrap().last_unlocked_at_ms,
        Some(retry)
    );
}

/// H23: the timer's tick writes and retries files; on a one-worker runtime another task still
/// runs while it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_slow_timer_tick_leaves_the_worker_to_other_tasks() {
    let directory = tempfile::tempdir().unwrap();
    let (state, _, _blocked) = timer_with_unwritable_activity(directory.path()).await;
    let ticker = tokio::spawn(async move {
        let ticked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Spawned from the worker that runs the tick, so it waits for that worker.
        let other = tokio::spawn({
            let ticked = std::sync::Arc::clone(&ticked);
            async move { ticked.load(Ordering::Acquire) }
        });
        // The failing write retries with sleeps between its attempts, as a busy disk makes it.
        assert_eq!(state.deadhand_tick_now(), DeadhandTick::Idle);
        ticked.store(true, Ordering::Release);
        other.await.unwrap()
    });
    assert!(
        !ticker.await.unwrap(),
        "no other task ran while the tick was still working"
    );
}

#[tokio::test]
async fn passwordless_background_ticks_do_not_count_as_use() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account_with_password(None).await.unwrap();
    let _ = state.deadhand_tick_now();
    assert_eq!(state.take_device_presence().0, 0);
    state.account_foreground();
    let _ = state.deadhand_tick_now();
    assert_ne!(state.take_device_presence().0, 0);
    let _ = state.deadhand_tick_now();
    assert_eq!(state.take_device_presence().0, 0);
}
