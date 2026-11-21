#![cfg(windows)]

use std::{sync::Arc, sync::atomic::Ordering, time::Duration};

use hub_core::ids::PairingSessionId;

use tokio::time::timeout;

use super::{
    AccountSnapshot, DesktopNetworkConfig, DesktopState, DesktopStateError, JoinerPairingAction,
    JoinerPairingSnapshot, NetworkOperationTestGate, NetworkOperationTestGates,
    StartedJoinerPairing,
    friend_control_tests::{COMMAND_WAIT, SHORT_WAIT},
    joiner_pairing::tests::fixture::seed_attempt,
};

/// Owns a lone joiner-side `DesktopState` (real `LocalOnly` endpoint mode via
/// a real embedded mailbox route, matching the proven pattern used by the
/// joiner-pairing fixtures elsewhere) with no owner/peer counterpart. These
/// tests only exercise the `Starting` reservation's own lock behavior (the
/// operation lock releasing around the real `start()` call), not full
/// pairing completion, so a peer is never required.
struct JoinerStartFixture {
    /// Kept alive (not `_`-prefixed) because the restart-based persisted-
    /// projection tests reopen a plain `DesktopState::open` on this same
    /// path after tearing the fixture down.
    directory: tempfile::TempDir,
    state: Arc<DesktopState>,
}

#[tokio::test]
async fn joiner_pairing_refresh_after_failed_approval_gets_a_new_code_and_pairs() {
    timeout(Duration::from_secs(60), async {
        let fixture = JoinerStartFixture::open().await;
        let directory = tempfile::tempdir().unwrap();

        let owner = Arc::new(
            DesktopState::open_with_network(
                Some(directory.path()),
                Some(DesktopNetworkConfig::local()),
            )
            .unwrap(),
        );
        let created = owner.create_account().await.unwrap();
        let words: Vec<_> = created.backup_words.split_whitespace().collect();
        owner
            .confirm_account_backup(
                hub_app::BACKUP_VERIFICATION_POSITIONS
                    .map(|p| words[p].to_owned())
                    .to_vec(),
            )
            .await
            .unwrap();
        let old = fixture.state.prepare_joiner_pairing().await.unwrap();
        let value = serde_json::to_value(&old.snapshot).unwrap();
        let old_code = value["account"]["pairing"]["pairing_code"]
            .as_str()
            .unwrap()
            .to_owned();
        let old_session = value["account"]["pairing"]["session_id"]
            .as_str()
            .unwrap()
            .to_owned();
        register_started(&fixture.state, old);
        owner.shutting_down.store(true, Ordering::Release);
        assert!(matches!(
            owner.approve_pairing(old_code.clone(), None).await,
            Err(DesktopStateError::PairingUnavailable)
        ));
        owner.shutting_down.store(false, Ordering::Release);
        let (fresh, duplicate) = tokio::join!(biased;
            fixture.state.prepare_joiner_pairing(),
            fixture.state.prepare_joiner_pairing(),
        );
        assert!(duplicate.is_err());
        let fresh = fresh.unwrap();
        let value = serde_json::to_value(&fresh.snapshot).unwrap();
        let code = value["account"]["pairing"]["pairing_code"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(code, old_code);
        assert_eq!(
            pairing_snapshot(&fixture.state)["replaced_previous_session"],
            true
        );
        assert_ne!(value["account"]["pairing"]["session_id"], old_session);
        assert_eq!(
            value["account"]["pairing"]["replaced_previous_session"],
            true
        );
        assert!(
            fixture
                .state
                .cancel_joiner_pairing(&old_session)
                .await
                .is_err()
        );
        let state = Arc::clone(&fixture.state);
        let (done, completed) = tokio::sync::oneshot::channel();
        let (settled, settled_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let result = fresh.attempt.complete(fresh.cancel, |_| {}).await;
            let completion = state
                .finish_joiner_pairing(fresh.attempt_id, result)
                .await
                .unwrap();
            done.send(completion.account_ready).unwrap();
            let _ = settled.send(());
        });
        fresh.task_registration.send(settled_rx).unwrap();
        let watcher_approver = Arc::clone(&owner);
        let watcher_joiner = Arc::clone(&fixture.state);
        let watcher = tokio::spawn(async move {
            loop {
                let session = watcher_approver
                    .approver_comparison
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .map(|active| active.session_id);
                if let Some(session) = session {
                    let session = super::encode_id(session.as_bytes());
                    let _ = watcher_joiner.answer_pairing_words(
                        session.clone(),
                        true,
                        watcher_joiner.right_picked_words_for_test(),
                    );
                    let _ = watcher_approver.answer_pairing_words(
                        session,
                        true,
                        watcher_approver.right_picked_words_for_test(),
                    );
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        owner.approve_pairing(code, None).await.unwrap();
        watcher.abort();
        assert!(completed.await.unwrap());
        assert!(matches!(
            fixture.state.snapshot().unwrap().account,
            AccountSnapshot::Ready(_)
        ));
        owner.shutdown_network().await;
        fixture.shutdown().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn joiner_pairing_refresh_keeps_authorized_recovery_and_failed_cleanup() {
    let (recovery, _) = JoinerStartFixture::open_recovery(194).await;
    let before = recovery
        .state
        .app
        .store()
        .current_pairing_attempt()
        .unwrap();
    assert!(recovery.state.prepare_joiner_pairing().await.is_err());
    assert_eq!(
        recovery
            .state
            .app
            .store()
            .current_pairing_attempt()
            .unwrap(),
        before
    );
    recovery.shutdown().await;
    let fixture = JoinerStartFixture::open().await;
    let old = fixture.state.prepare_joiner_pairing().await.unwrap();
    let before = fixture.state.app.store().current_pairing_attempt().unwrap();
    register_started(&fixture.state, old);
    let blocked = fixture.directory.path().join("pairing-attempt.current.tmp");
    std::fs::create_dir(&blocked).unwrap();
    assert!(fixture.state.prepare_joiner_pairing().await.is_err());
    assert_eq!(
        fixture.state.app.store().current_pairing_attempt().unwrap(),
        before
    );
    std::fs::remove_dir(blocked).unwrap();
    fixture.shutdown().await;
}

impl JoinerStartFixture {
    async fn open() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(
            DesktopState::open_with_network(
                Some(directory.path()),
                Some(DesktopNetworkConfig::local()),
            )
            .unwrap(),
        );
        Self { directory, state }
    }

    /// Opens on a directory pre-seeded with a bound, resumable pairing
    /// attempt (journal and device vault both present, not discarding), so
    /// startup projects `JoinerPairingState::Recovery { .. }` and
    /// `PendingPairingRecovery::start` can succeed without any live source
    /// device (it only needs to unlock the vault, bind an endpoint, and
    /// revalidate the store's resumable status).
    async fn open_recovery(session_marker: u8) -> (Self, PairingSessionId) {
        let directory = tempfile::tempdir().unwrap();
        let session = seed_attempt(directory.path(), session_marker, true, true, false).await;
        let state = Arc::new(
            DesktopState::open_with_network(
                Some(directory.path()),
                Some(DesktopNetworkConfig::local()),
            )
            .unwrap(),
        );
        (Self { directory, state }, session)
    }

    async fn shutdown(self) {
        assert!(self.state.shutdown_network().await.is_clean());
    }
}

fn session_text(session: PairingSessionId) -> String {
    data_encoding::HEXLOWER.encode(session.as_bytes())
}

fn pairing_snapshot(state: &DesktopState) -> serde_json::Value {
    let snapshot = serde_json::to_value(state.snapshot().unwrap()).unwrap();
    snapshot["account"]["pairing"].clone()
}

/// Spawns the completion task for a successfully started fresh pairing so
/// shutdown has a normal `Active` pairing to cancel and drain, matching the
/// established fixture pattern (`PairingFixture`, `cancelling_joiner_pairing_
/// clears_waiting_code_and_returns_to_idle`).
fn register_started(state: &Arc<DesktopState>, started: StartedJoinerPairing) {
    let StartedJoinerPairing {
        attempt_id,
        attempt,
        cancel,
        task_registration,
        ..
    } = started;
    let task_state = Arc::clone(state);
    let (done, completed) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let result = attempt.complete(cancel, |_| {}).await;
        task_state.finish_joiner_pairing(attempt_id, result).await;
        let _ = done.send(());
    });
    task_registration.send(completed).unwrap();
}

async fn clear_gates(state: &DesktopState) {
    *state.joiner_pairing_start_gates.lock().await = NetworkOperationTestGates::default();
}

#[tokio::test]
async fn queries_progress_while_joiner_pairing_start_is_parked() {
    timeout(Duration::from_secs(30), async {
        let fixture = JoinerStartFixture::open().await;
        let gate = NetworkOperationTestGate::default();
        *fixture.state.joiner_pairing_start_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(gate.clone()),
            before_commit: None,
        };
        let state = Arc::clone(&fixture.state);
        let prepare = tokio::spawn(async move { state.prepare_joiner_pairing().await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("prepare must reach its network gate");

        // `operations` is free while the reservation waits at the gate: an
        // unrelated query completes quickly instead of queueing behind the
        // in-flight endpoint bind (the bug this slice fixes). The account
        // isn't ready, so the query itself is expected to error; only the
        // absence of a timeout matters here.
        let _ = timeout(SHORT_WAIT, fixture.state.recent_activity())
            .await
            .expect("recent activity must not wait for the parked pairing start");
        let _ = timeout(SHORT_WAIT, fixture.state.activity_page(None))
            .await
            .expect("activity page must not wait for the parked pairing start");
        assert!(!prepare.is_finished());

        gate.release();
        let started = timeout(COMMAND_WAIT, prepare)
            .await
            .expect("prepare must finish after the gate releases")
            .unwrap()
            .unwrap();
        assert!(matches!(
            started.snapshot.account,
            AccountSnapshot::Uninitialized {
                pairing: Some(JoinerPairingSnapshot::Waiting { .. })
            }
        ));

        clear_gates(&fixture.state).await;
        register_started(&fixture.state, started);
        fixture.shutdown().await;
    })
    .await
    .expect("queries-progress test must not hang");
}

#[tokio::test]
async fn second_prepare_during_parked_joiner_start_reports_pairing_in_progress() {
    timeout(Duration::from_secs(30), async {
        let fixture = JoinerStartFixture::open().await;
        let gate = NetworkOperationTestGate::default();
        *fixture.state.joiner_pairing_start_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(gate.clone()),
            before_commit: None,
        };
        let state = Arc::clone(&fixture.state);
        let prepare = tokio::spawn(async move { state.prepare_joiner_pairing().await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("prepare must reach its network gate");

        assert!(matches!(
            timeout(SHORT_WAIT, fixture.state.prepare_joiner_pairing())
                .await
                .expect("second prepare must not wait for the parked start"),
            Err(DesktopStateError::PairingInProgress)
        ));
        assert!(!prepare.is_finished());

        gate.release();
        let started = timeout(COMMAND_WAIT, prepare)
            .await
            .expect("prepare must finish after the gate releases")
            .unwrap()
            .unwrap();

        clear_gates(&fixture.state).await;
        register_started(&fixture.state, started);
        fixture.shutdown().await;
    })
    .await
    .expect("second-prepare test must not hang");
}

#[tokio::test]
async fn create_account_during_parked_joiner_start_reports_pairing_in_progress() {
    timeout(Duration::from_secs(30), async {
        let fixture = JoinerStartFixture::open().await;
        let gate = NetworkOperationTestGate::default();
        *fixture.state.joiner_pairing_start_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(gate.clone()),
            before_commit: None,
        };
        let state = Arc::clone(&fixture.state);
        let prepare = tokio::spawn(async move { state.prepare_joiner_pairing().await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("prepare must reach its network gate");

        assert!(matches!(
            timeout(SHORT_WAIT, fixture.state.create_account())
                .await
                .expect("create_account must not wait for the parked start"),
            Err(DesktopStateError::PairingInProgress)
        ));
        assert!(!prepare.is_finished());

        gate.release();
        let started = timeout(COMMAND_WAIT, prepare)
            .await
            .expect("prepare must finish after the gate releases")
            .unwrap()
            .unwrap();

        clear_gates(&fixture.state).await;
        register_started(&fixture.state, started);
        fixture.shutdown().await;
    })
    .await
    .expect("create-account-during-parked-start test must not hang");
}

#[tokio::test]
async fn shutdown_during_parked_joiner_start_closes_cleanly_without_activation() {
    timeout(Duration::from_secs(30), async {
        let fixture = JoinerStartFixture::open().await;
        let gate = NetworkOperationTestGate::default();
        *fixture.state.joiner_pairing_start_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(gate.clone()),
            before_commit: None,
        };
        let state = Arc::clone(&fixture.state);
        let prepare = tokio::spawn(async move { state.prepare_joiner_pairing().await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("prepare must reach its network gate");

        let shutdown_state = Arc::clone(&fixture.state);
        let shutdown = tokio::spawn(async move { shutdown_state.shutdown_network().await });
        timeout(SHORT_WAIT, async {
            while !fixture.state.shutting_down.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("shutdown must begin while the pairing start is parked");
        assert!(!shutdown.is_finished());

        gate.release();
        let prepared = timeout(COMMAND_WAIT, prepare)
            .await
            .expect("prepare must finish after the gate releases")
            .unwrap();
        assert!(matches!(prepared, Err(DesktopStateError::PairingStart)));

        let outcome = timeout(COMMAND_WAIT, shutdown)
            .await
            .expect("shutdown must finish once the parked start resolves")
            .unwrap();
        assert!(outcome.is_clean());
        assert!(fixture.state.joiner_pairing_task.lock().unwrap().is_none());
        assert_eq!(pairing_snapshot(&fixture.state), serde_json::Value::Null);

        clear_gates(&fixture.state).await;
    })
    .await
    .expect("shutdown-during-parked-start test must not hang");
}

#[tokio::test]
async fn stale_joiner_pairing_start_restores_idle_without_activation() {
    timeout(Duration::from_secs(30), async {
        let fixture = JoinerStartFixture::open().await;
        let gate = NetworkOperationTestGate::default();
        *fixture.state.joiner_pairing_start_gates.lock().await = NetworkOperationTestGates {
            before_network: None,
            before_commit: Some(gate.clone()),
        };
        let state = Arc::clone(&fixture.state);
        let prepare = tokio::spawn(async move { state.prepare_joiner_pairing().await });
        timeout(COMMAND_WAIT, gate.wait_until_entered())
            .await
            .expect("prepare must reach its commit gate after a real endpoint bind");

        // Flip the shutdown flag directly (without driving the full
        // shutdown sequence) so `resolve_pairing_start`'s own staleness
        // check is exercised in isolation from `shutdown_joiner_pairing`'s
        // `done` handshake, which the shutdown-focused tests already cover.
        fixture.state.shutting_down.store(true, Ordering::Release);
        gate.release();

        let result = timeout(COMMAND_WAIT, prepare)
            .await
            .expect("prepare must finish after the gate releases")
            .unwrap();
        assert!(matches!(result, Err(DesktopStateError::PairingStart)));
        assert!(fixture.state.joiner_pairing_task.lock().unwrap().is_none());
        assert_eq!(pairing_snapshot(&fixture.state), serde_json::Value::Null);

        clear_gates(&fixture.state).await;
        fixture.shutdown().await;
    })
    .await
    .expect("stale-fresh-start test must not hang");
}

#[tokio::test]
async fn cancel_during_parked_joiner_start_discards_without_activation() {
    timeout(Duration::from_secs(30), async {
        let (fixture, session) = JoinerStartFixture::open_recovery(190).await;
        let expected = session_text(session);
        let initial = pairing_snapshot(&fixture.state);
        assert_eq!(initial["state"], "recovery");
        assert_eq!(initial["session_id"], expected);

        let gate = NetworkOperationTestGate::default();
        *fixture.state.joiner_pairing_start_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(gate.clone()),
            before_commit: None,
        };
        let state = Arc::clone(&fixture.state);
        let recovery_expected = expected.clone();
        let prepare =
            tokio::spawn(async move { state.prepare_pairing_recovery(&recovery_expected).await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("recovery prepare must reach its network gate");

        // A starting recovery already carries its (pre-existing) session id,
        // so `cancel_joiner_pairing` can target it directly, unlike a
        // starting fresh pairing which has no session id yet.
        let cancelled = timeout(SHORT_WAIT, fixture.state.cancel_joiner_pairing(&expected))
            .await
            .expect("cancel must not wait for the parked recovery start")
            .unwrap();
        let JoinerPairingAction::Snapshot {
            snapshot,
            account_ready,
        } = cancelled
        else {
            panic!("cancelling a starting recovery reuses its own reservation, not a new task");
        };
        assert!(!account_ready);
        let cancelled_pairing =
            serde_json::to_value(snapshot).unwrap()["account"]["pairing"].clone();
        // The rendered snapshot keeps showing the recovery fields while the
        // cancel is still in flight; only the final resolution below is
        // destructive.
        assert_eq!(cancelled_pairing["state"], "recovery");
        assert!(!prepare.is_finished());
        let cancelled_revision = fixture.state.revision();

        gate.release();
        let result = timeout(COMMAND_WAIT, prepare)
            .await
            .expect("recovery prepare must finish after the gate releases")
            .unwrap();
        assert!(matches!(result, Err(DesktopStateError::PairingRecovery)));
        // The destructive Recovery -> Idle transition is published as a new
        // revision, which the failed resume command emits.
        assert!(fixture.state.revision() > cancelled_revision);
        assert!(fixture.state.joiner_pairing_task.lock().unwrap().is_none());
        // An explicit user cancel must end in exactly the same outcome as
        // cancelling an `Active` recovery today: the persisted attempt is
        // destructively discarded and the in-memory state lands on `Idle`,
        // not a resurrected `Recovery`.
        assert_eq!(pairing_snapshot(&fixture.state), serde_json::Value::Null);

        clear_gates(&fixture.state).await;

        // Verify the PERSISTED projection too, not just the in-memory
        // snapshot: reopening on the same directory after a clean shutdown
        // must show no resumable attempt at all.
        let JoinerStartFixture {
            directory, state, ..
        } = fixture;
        assert!(state.shutdown_network().await.is_clean());
        drop(state);

        let reopened = DesktopState::open(Some(directory.path())).unwrap();
        assert_eq!(
            serde_json::to_value(reopened.snapshot().unwrap()).unwrap()["account"]["pairing"],
            serde_json::Value::Null
        );
    })
    .await
    .expect("cancel-during-parked-recovery-start test must not hang");
}

#[tokio::test]
async fn pairing_recovery_start_releases_operations_and_restores_recovery_state_when_stale() {
    timeout(Duration::from_secs(30), async {
        let (fixture, session) = JoinerStartFixture::open_recovery(191).await;
        let expected = session_text(session);

        let network_gate = NetworkOperationTestGate::default();
        let commit_gate = NetworkOperationTestGate::default();
        *fixture.state.joiner_pairing_start_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(network_gate.clone()),
            before_commit: Some(commit_gate.clone()),
        };
        let state = Arc::clone(&fixture.state);
        let recovery_expected = expected.clone();
        let prepare =
            tokio::spawn(async move { state.prepare_pairing_recovery(&recovery_expected).await });
        timeout(SHORT_WAIT, network_gate.wait_until_entered())
            .await
            .expect("recovery prepare must reach its network gate");

        // `operations` is free while the real vault unlock, endpoint bind,
        // and store revalidation run outside the lock.
        let _ = timeout(SHORT_WAIT, fixture.state.recent_activity())
            .await
            .expect("recent activity must not wait for the parked recovery start");
        network_gate.release();

        timeout(COMMAND_WAIT, commit_gate.wait_until_entered())
            .await
            .expect("recovery prepare must reach its commit gate after a real start");
        fixture.state.shutting_down.store(true, Ordering::Release);
        commit_gate.release();

        let result = timeout(COMMAND_WAIT, prepare)
            .await
            .expect("recovery prepare must finish after the gate releases")
            .unwrap();
        assert!(matches!(result, Err(DesktopStateError::PairingRecovery)));
        assert!(fixture.state.joiner_pairing_task.lock().unwrap().is_none());
        // A non-cancel (shutdown-triggered) stale start must not destroy the
        // resumable attempt: its endpoint is released via `Drop` only, never
        // through the discard-triggering cancel path, so the in-memory state
        // restores the exact prior `Recovery` snapshot.
        let restored = pairing_snapshot(&fixture.state);
        assert_eq!(restored["state"], "recovery");
        assert_eq!(restored["session_id"], expected);

        clear_gates(&fixture.state).await;

        // Verify the PERSISTED projection too: reopening on the same
        // directory after a clean shutdown must still show the same
        // resumable recovery attempt, not a discarded one.
        let JoinerStartFixture {
            directory, state, ..
        } = fixture;
        assert!(state.shutdown_network().await.is_clean());
        drop(state);

        let reopened = DesktopState::open(Some(directory.path())).unwrap();
        let reopened_pairing =
            serde_json::to_value(reopened.snapshot().unwrap()).unwrap()["account"]["pairing"]
                .clone();
        assert_eq!(reopened_pairing["state"], "recovery");
        assert_eq!(reopened_pairing["session_id"], expected);
    })
    .await
    .expect("recovery-start-stale test must not hang");
}

/// S11: the pairing lock stays fail-closed. A panic while it is held leaves it poisoned, and
/// every reader reports the state as unavailable instead of trusting what the panic interrupted.
#[tokio::test]
async fn a_poisoned_joiner_pairing_lock_stays_fail_closed() {
    let fixture = JoinerStartFixture::open().await;
    let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = fixture.state.joiner_pairing.lock().unwrap();
        panic!("poison the joiner pairing lock");
    }));
    assert!(poisoned.is_err());
    assert!(matches!(
        fixture.state.joiner_pairing_snapshot(),
        Err(DesktopStateError::StateUnavailable)
    ));
    assert!(!fixture.state.pairing_attempt_stopped());
    assert!(matches!(
        fixture.state.require_joiner_pairing_inactive(),
        Err(DesktopStateError::StateUnavailable)
    ));
}
