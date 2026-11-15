#![cfg(windows)]

use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use hub_core::ids::PairingSessionId;

pub(in crate::state) mod fixture;
use fixture::{device_vault_path, seed_attempt};

use super::{DesktopState, JoinerPairingAction, JoinerPairingAttemptError, StartedJoinerPairing};

const TIMEOUT: Duration = Duration::from_secs(10);

/// T49: the joiner snapshot carries the four words and the approving account.
#[test]
fn joiner_snapshot_shows_comparing_with_words_and_account() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let session = PairingSessionId::from_bytes([7; 16]);
    *state.joiner_pairing.lock().unwrap() =
        super::JoinerPairingState::Active(super::ActivePairing {
            replaced_previous_session: false,
            attempt_id: 1,
            session_id: session,
            stage: super::ActivePairingStage::Comparing,
            pairing_code: None,
            expires_at_ms: 0,
            cancel: None,
            comparison: None,
            comparing: Some(super::ComparingWords {
                words: [
                    "merge".into(),
                    "live".into(),
                    "lumber".into(),
                    "hard".into(),
                ],
                approver_account_id: "aa".repeat(32),
                approver_display_name: Some("Alice".into()),
                expires_at_ms: 12_000,
                confirmed: false,
            }),
        });
    let snapshot = state.snapshot().unwrap();
    let super::super::AccountSnapshot::Uninitialized {
        pairing:
            Some(crate::state::joiner_pairing::JoinerPairingSnapshot::Comparing {
                words,
                approver_display_name,
                ..
            }),
    } = snapshot.account
    else {
        panic!("the comparing joiner snapshot was not projected");
    };
    assert_eq!(words, ["merge", "live", "lumber", "hard"]);
    assert_eq!(approver_display_name.as_deref(), Some("Alice"));
}

#[tokio::test]
async fn expired_unbound_pairing_completion_retires_the_fence_for_retry() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let session = PairingSessionId::from_bytes([196; 16]);
    state.app.store().begin_pairing_attempt(session).unwrap();
    *state.joiner_pairing.lock().unwrap() =
        super::JoinerPairingState::Active(super::ActivePairing {
            replaced_previous_session: false,
            attempt_id: 1,
            session_id: session,
            stage: super::ActivePairingStage::Waiting,
            pairing_code: Some(zeroize::Zeroizing::new("expired".to_owned())),
            expires_at_ms: 0,
            cancel: None,
            comparison: None,
            comparing: None,
        });
    state
        .finish_joiner_pairing(
            1,
            Err(JoinerPairingAttemptError::Fresh(
                hub_app::DevicePairingError::Timeout,
            )),
        )
        .await
        .unwrap();
    assert!(
        state
            .app
            .store()
            .current_pairing_attempt()
            .unwrap()
            .is_none()
    );
    assert_eq!(pairing(&state)["reason"], "timed_out");
    let (attempt, _, _) = state.reserve_fresh_pairing_start().await.unwrap();
    state.restore_after_start_failure(attempt).await;
    state.shutdown_network().await;
}

#[tokio::test]
async fn pairing_start_reservations_capture_the_saved_custom_relays() {
    for recovery in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let expected = if recovery {
            Some(seed_attempt(directory.path(), 188, true, true, false).await)
        } else {
            None
        };
        let url = "https://relay.example.org/";
        std::fs::write(
            directory.path().join("relay-settings.json"),
            serde_json::to_vec(&serde_json::json!({"choice": "custom", "urls": [url]})).unwrap(),
        )
        .unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let (attempt_id, _, relays) = match expected {
            Some(session) => state.reserve_recovery_pairing_start(session).await.unwrap(),
            None => state.reserve_fresh_pairing_start().await.unwrap(),
        };
        assert_eq!(
            relays,
            hub_net::RelayChoice::Custom(hub_net::CustomRelays::parse(&[url]).unwrap())
        );
        state.restore_after_start_failure(attempt_id).await;
    }
}

/// R7-4: a Private connection choice reaches the pairing start as relay-only, also while the
/// network is not configured (its mailbox did not start, or the network is disabled).
#[tokio::test]
async fn pairing_start_reservations_take_the_private_choice_without_a_network() {
    for recovery in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let expected = if recovery {
            Some(seed_attempt(directory.path(), 189, true, true, false).await)
        } else {
            None
        };
        std::fs::write(
            directory.path().join("connection-privacy.json"),
            br#"{"connection_privacy":"private"}"#,
        )
        .unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        assert!(!state.network.lock().await.is_configured());
        let (attempt_id, mode, _) = match expected {
            Some(session) => state.reserve_recovery_pairing_start(session).await.unwrap(),
            None => state.reserve_fresh_pairing_start().await.unwrap(),
        };
        assert_eq!(mode, hub_net::EndpointMode::RelayOnly);
        state.restore_after_start_failure(attempt_id).await;
    }
}

#[tokio::test]
#[ignore = "creates an owned encrypted fixture for the native pairing UI harness"]
async fn write_native_orphan_fixture() {
    let directory = std::path::PathBuf::from(
        std::env::var_os("HUB_NATIVE_PAIRING_FIXTURE_DIR")
            .expect("native fixture directory must be explicitly provided"),
    );
    assert!(
        directory.is_absolute(),
        "native fixture directory must be absolute"
    );
    // create_dir rejects an existing target and requires the harness-owned parent.
    std::fs::create_dir(&directory).expect("native fixture directory must be new");
    seed_attempt(&directory, 187, false, true, false).await;
}

#[tokio::test]
async fn ready_pairing_completion_projects_ready_and_preserves_identity() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    assert!(state.create_account().await.is_ok());
    let identity = state.app.store().local_identity().unwrap().unwrap();
    let action = state.finish_ready_pairing().unwrap();
    let JoinerPairingAction::Snapshot {
        snapshot,
        account_ready,
    } = action
    else {
        panic!("ready identity must produce a snapshot without starting a task");
    };
    assert!(account_ready);
    let snapshot = serde_json::to_value(snapshot).unwrap();
    assert_eq!(snapshot["account"]["state"], "ready");
    assert_eq!(state.app.store().local_identity().unwrap(), Some(identity));
    assert!(state.joiner_pairing_task.lock().unwrap().is_none());
    tokio::time::timeout(TIMEOUT, state.shutdown_network())
        .await
        .unwrap();
}

#[tokio::test]
async fn cancelled_completion_with_inspection_error_preserves_discard_required() {
    for discarded in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let session = seed_attempt(directory.path(), 185, false, true, false).await;
        let state = Arc::new(DesktopState::open(Some(directory.path())).unwrap());
        let JoinerPairingAction::Started(started) = state
            .cancel_joiner_pairing(&session_text(session))
            .await
            .unwrap()
        else {
            panic!("discard must create an owned task");
        };
        let vault = device_vault_path(directory.path());
        let temporary = directory.path().join("pairing-attempt.current.tmp");
        std::fs::create_dir(&temporary).unwrap();
        assert!(state.app.pairing_recovery_status().is_err());
        let StartedJoinerPairing {
            attempt_id,
            task_registration,
            ..
        } = started;
        let owner = Arc::clone(&state);
        let (done, completed) = tokio::sync::oneshot::channel();
        // Exercise the completion callback without executing the destructive cleanup.
        let task = tokio::spawn(async move {
            let error = if discarded {
                JoinerPairingAttemptError::Discarded
            } else {
                JoinerPairingAttemptError::Fresh(hub_app::DevicePairingError::Cancelled)
            };
            owner.finish_joiner_pairing(attempt_id, Err(error)).await;
            let _ = done.send(());
        });
        task_registration.send(task).unwrap();
        await_completion(&state, completed).await;
        let snapshot = pairing(&state);
        assert_eq!(snapshot["state"], "discard_required");
        assert_eq!(snapshot["session_id"], session_text(session));
        assert_eq!(snapshot["discard_started"], true);
        assert!(state.prepare_joiner_pairing().await.is_err());
        assert!(directory.path().join("pairing-attempt.current").is_file());
        assert!(vault.is_file());
        assert!(temporary.is_dir());

        std::fs::remove_dir(&temporary).unwrap();
        let JoinerPairingAction::Started(retry) = state
            .cancel_joiner_pairing(&session_text(session))
            .await
            .unwrap()
        else {
            panic!("failed inspection must leave discard retryable");
        };
        let completed = register_started(Arc::clone(&state), retry);
        await_completion(&state, completed).await;
        assert!(pairing(&state).is_null());
    }
}

#[tokio::test]
async fn dormant_cancel_cannot_start_during_or_after_shutdown() {
    for queued in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let session = seed_attempt(directory.path(), 186, false, true, false).await;
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let revision = state.revision.load(Ordering::Acquire);
        let expected = session_text(session);
        if queued {
            let operation = state.operations.write().await;
            let cancel = state.cancel_joiner_pairing(&expected);
            tokio::pin!(cancel);
            tokio::select! {
                biased;
                _ = &mut cancel => panic!("cancel must wait for the operation owner"),
                () = std::future::ready(()) => {}
            }
            state.shutting_down.store(true, Ordering::Release);
            drop(operation);
            assert!(
                tokio::time::timeout(TIMEOUT, cancel)
                    .await
                    .unwrap()
                    .is_err()
            );
        } else {
            state.shutting_down.store(true, Ordering::Release);
            assert!(state.cancel_joiner_pairing(&expected).await.is_err());
        }
        assert!(state.joiner_pairing_task.lock().unwrap().is_none());
        assert_eq!(state.revision.load(Ordering::Acquire), revision);
        let fence = state
            .app
            .store()
            .current_pairing_attempt()
            .unwrap()
            .unwrap();
        assert_eq!(fence.session_id, session);
        assert!(!fence.discarding);
        let snapshot = pairing(&state);
        assert_eq!(snapshot["state"], "discard_required");
        assert_eq!(snapshot["discard_started"], false);
        assert!(device_vault_path(directory.path()).is_file());
    }
}

fn session_text(session: PairingSessionId) -> String {
    data_encoding::HEXLOWER.encode(session.as_bytes())
}

fn pairing(state: &DesktopState) -> serde_json::Value {
    let snapshot = serde_json::to_value(state.snapshot().unwrap()).unwrap();
    assert_eq!(snapshot["account"]["state"], "uninitialized");
    snapshot["account"]["pairing"].clone()
}

fn register_started(
    state: Arc<DesktopState>,
    started: StartedJoinerPairing,
) -> tokio::sync::oneshot::Receiver<()> {
    let StartedJoinerPairing {
        attempt_id,
        attempt,
        cancel,
        task_registration,
        ..
    } = started;
    let (done, completed) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let result = attempt.complete(cancel, |_| {}).await;
        state.finish_joiner_pairing(attempt_id, result).await;
        let _ = done.send(());
    });
    task_registration.send(task).unwrap();
    completed
}

async fn await_completion(state: &DesktopState, completed: tokio::sync::oneshot::Receiver<()>) {
    tokio::time::timeout(TIMEOUT, completed)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(TIMEOUT, state.shutdown_joiner_pairing())
        .await
        .unwrap();
}

#[tokio::test]
async fn startup_projects_bound_missing_journal_with_or_without_matching_vault() {
    for keep_vault in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let session = seed_attempt(directory.path(), 181, false, keep_vault, false).await;
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let snapshot = pairing(&state);
        assert_eq!(snapshot["state"], "discard_required");
        assert_eq!(snapshot["session_id"], session_text(session));
        assert_eq!(snapshot["discard_started"], false);
        assert!(snapshot.get("pairing_code").is_none());
        assert!(
            state
                .prepare_pairing_recovery(&session_text(session))
                .await
                .is_err()
        );
        assert!(
            state
                .app
                .store()
                .current_pairing_attempt()
                .unwrap()
                .is_some()
        );
    }
}

#[tokio::test]
async fn discarding_restart_rejects_resume_and_completes_owned_cleanup() {
    for keep_journal in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let session = seed_attempt(directory.path(), 182, keep_journal, true, true).await;
        let state = Arc::new(DesktopState::open(Some(directory.path())).unwrap());
        let snapshot = pairing(&state);
        assert_eq!(snapshot["state"], "discard_required");
        assert_eq!(snapshot["discard_started"], true);
        assert_eq!(snapshot["session_id"], session_text(session));
        assert!(
            state
                .prepare_pairing_recovery(&session_text(session))
                .await
                .is_err()
        );
        let JoinerPairingAction::Started(started) = state
            .cancel_joiner_pairing(&session_text(session))
            .await
            .unwrap()
        else {
            panic!("unfinished discard must create an owned cleanup task");
        };
        let completed = register_started(Arc::clone(&state), started);
        await_completion(&state, completed).await;
        assert!(pairing(&state).is_null());
        assert!(
            state
                .app
                .store()
                .current_pairing_attempt()
                .unwrap()
                .is_none()
        );
        assert!(!directory.path().join("paired-identity.pending").exists());
    }
}

#[tokio::test]
async fn successful_discard_allows_retry_and_stale_actions_cannot_target_new_attempt() {
    let directory = tempfile::tempdir().unwrap();
    let old_session = seed_attempt(directory.path(), 183, false, true, false).await;
    let state = Arc::new(
        DesktopState::open_with_network(
            Some(directory.path()),
            Some(crate::network::DesktopNetworkConfig::local()),
        )
        .unwrap(),
    );
    let JoinerPairingAction::Started(started) = state
        .cancel_joiner_pairing(&session_text(old_session))
        .await
        .unwrap()
    else {
        panic!("orphan discard must be owned");
    };
    let completed = register_started(Arc::clone(&state), started);
    await_completion(&state, completed).await;
    assert!(pairing(&state).is_null());
    let retry = state.prepare_joiner_pairing().await.unwrap();
    let new_session = retry.attempt.session_id();
    let completed = register_started(Arc::clone(&state), retry);
    let old_cancel_rejected = state
        .cancel_joiner_pairing(&session_text(old_session))
        .await
        .is_err();
    let old_resume_rejected = state
        .prepare_pairing_recovery(&session_text(old_session))
        .await
        .is_err();
    let observed = pairing(&state);
    let fence = state
        .app
        .store()
        .current_pairing_attempt()
        .unwrap()
        .unwrap();
    let still_new = observed["session_id"] == session_text(new_session)
        && observed["state"] == "waiting"
        && fence.session_id == new_session
        && !fence.discarding;
    let legitimate_cancel = state
        .cancel_joiner_pairing(&session_text(new_session))
        .await;
    tokio::time::timeout(TIMEOUT, state.shutdown_joiner_pairing())
        .await
        .unwrap();
    await_completion(&state, completed).await;
    tokio::time::timeout(TIMEOUT, state.shutdown_network())
        .await
        .unwrap();

    assert_ne!(new_session, old_session);
    assert!(old_cancel_rejected && old_resume_rejected && still_new);
    assert!(matches!(
        legitimate_cancel,
        Ok(JoinerPairingAction::Snapshot {
            account_ready: false,
            ..
        })
    ));
    assert!(pairing(&state).is_null());
    assert!(
        state
            .app
            .store()
            .current_pairing_attempt()
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn conflicting_material_is_not_reclassified_and_active_identity_is_preserved() {
    let directory = tempfile::tempdir().unwrap();
    let session = seed_attempt(directory.path(), 184, false, true, false).await;
    let path = device_vault_path(directory.path());
    let mut corrupt = std::fs::read(&path).unwrap();
    corrupt.truncate(1);
    std::fs::write(&path, &corrupt).unwrap();
    assert!(DesktopState::open(Some(directory.path())).is_err());
    assert!(std::fs::read(&path).unwrap() == corrupt);

    let active_directory = tempfile::tempdir().unwrap();
    let active = DesktopState::open(Some(active_directory.path())).unwrap();
    assert!(active.create_account().await.is_ok());
    let identity = active.app.store().local_identity().unwrap();
    assert!(
        active
            .cancel_joiner_pairing(&session_text(session))
            .await
            .is_err()
    );
    assert!(
        active
            .prepare_pairing_recovery(&session_text(session))
            .await
            .is_err()
    );
    assert_eq!(active.app.store().local_identity().unwrap(), identity);
    tokio::time::timeout(TIMEOUT, active.shutdown_network())
        .await
        .unwrap();
}

/// P-DEVICE-CAP: a joiner the approver refused for the device limit fails
/// with its own reason, not the generic one, and is no cancellation: the
/// attempt was already discarded once, in `hub_app`, and the desktop
/// discards nothing more.
#[test]
fn a_device_limit_refusal_fails_with_its_own_reason() {
    let error = JoinerPairingAttemptError::Fresh(hub_app::DevicePairingError::DeviceLimitReached);
    assert!(!error.is_cancelled());
    assert_eq!(
        serde_json::to_value(error.failure()).unwrap(),
        serde_json::json!("device_limit")
    );
}

/// 0.0.1 test #80: a catch-up a device refused fails with its own reason, so
/// the recovery card says why Resume did not finish; a lost connection does not.
#[test]
fn a_refused_catch_up_fails_with_its_own_reason() {
    use hub_app::sync::{DeviceSyncErrorDetail, DeviceSyncNetworkError};
    use hub_app::{DevicePairingError, PairingCatchUpError, PairingRecoveryError};
    let catch_up = |error| PairingCatchUpError::DeviceSync(Box::new(error));
    let refused = || {
        catch_up(DeviceSyncNetworkError::RemoteError {
            code: hub_core::wire::DeviceSyncErrorCode::PROTOCOL,
            detail: DeviceSyncErrorDetail::Rejected,
        })
    };
    for error in [
        JoinerPairingAttemptError::Recovery(PairingRecoveryError::CatchUp(Box::new(refused()))),
        JoinerPairingAttemptError::Fresh(DevicePairingError::CatchUp(refused())),
    ] {
        assert!(!error.is_cancelled());
        assert_eq!(
            serde_json::to_value(error.failure()).unwrap(),
            serde_json::json!("sync_refused")
        );
    }
    let lost = catch_up(DeviceSyncNetworkError::ConnectionTimeout);
    let lost = JoinerPairingAttemptError::Recovery(PairingRecoveryError::CatchUp(Box::new(lost)));
    assert_eq!(
        serde_json::to_value(lost.failure()).unwrap(),
        serde_json::json!("failed")
    );
}

/// Swarm chaos run 2026-10-14: a start whose network had no route for the
/// code yet fails with its own retryable code, which the app words as
/// "waiting for the network", and every other start failure with the
/// generic one -- an unreachable network is never an invalid code.
#[test]
fn a_start_without_a_network_route_fails_as_not_ready() {
    let code = |error: &hub_app::DevicePairingError| {
        let command = crate::commands::CommandError::from(super::pairing_start_error(error));
        serde_json::to_value(command).unwrap()["code"].clone()
    };
    assert_eq!(
        code(&hub_app::DevicePairingError::NetworkNotReady),
        serde_json::json!("pairing_network_not_ready")
    );
    assert_eq!(
        code(&hub_app::DevicePairingError::PairingCode(
            hub_core::pairing_code::PairingCodeError::InvalidPayload
        )),
        serde_json::json!("pairing_start_failed")
    );
}

#[test]
fn recovery_snapshot_distinguishes_unconfirmed_approval_from_installed_catch_up() {
    for stage in [
        None,
        Some(hub_store::PairingBootstrapStage::HistoryUnavailable),
    ] {
        let snapshot =
            super::JoinerPairingState::from_recovery(Some(hub_app::PairingRecoveryStatus {
                session_id: PairingSessionId::from_bytes([197; 16]),
                account_id: None,
                stage,
                kind: hub_app::PairingRecoveryKind::Resumable,
            }))
            .snapshot()
            .unwrap();
        let value = serde_json::to_value(snapshot).unwrap();
        assert_eq!(value["state"], "recovery");
        assert_eq!(value["bootstrap_pending"], stage.is_none());
        assert_eq!(value["history_unavailable"], stage.is_some());
    }
}

#[tokio::test]
async fn a_starting_recovery_is_not_reported_as_a_stopped_owner() {
    let directory = tempfile::tempdir().unwrap();
    let session = seed_attempt(directory.path(), 198, true, true, false).await;
    let state = DesktopState::open(Some(directory.path())).unwrap();
    assert!(state.pairing_attempt_stopped());
    let (attempt, _, _) = state.reserve_recovery_pairing_start(session).await.unwrap();
    // Starting deliberately keeps projecting Recovery in the UI.
    assert_eq!(pairing(&state)["state"], "recovery");
    assert!(!state.pairing_attempt_stopped());
    state.restore_after_start_failure(attempt).await;
    assert!(state.pairing_attempt_stopped());
    state.shutdown_network().await;
}
