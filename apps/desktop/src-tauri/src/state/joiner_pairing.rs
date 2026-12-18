use hub_core::sync::LockExt;
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use hub_app::{
    DevicePairingError, DevicePairingProgress, DevicePairingReport, PairingRecoveryError,
    PendingDevicePairing, PendingPairingRecovery,
};
use hub_core::ids::PairingSessionId;
use hub_net::{EndpointMode, RelayChoice};
use hub_store::PairingBootstrapStage;
use tokio::sync::{Notify, oneshot};
use zeroize::Zeroizing;

#[cfg(test)]
use super::enter_network_operation_gate;
use super::{AppSnapshot, DesktopState, DesktopStateError, StartupAccount};

mod completion;
mod discard;
mod snapshot;
#[cfg(test)]
// Widened so the sibling `state::joiner_pairing_lock_tests` module can reach
// the shared `seed_attempt`/`device_vault_path` recovery fixtures instead of
// duplicating them.
pub(in crate::state) mod tests;
pub(super) use snapshot::{JoinerPairingSnapshot, PairingFailureSnapshot};

#[cfg(test)]
#[tokio::test]
async fn back_then_immediate_refresh_drains_the_old_joiner() {
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(DesktopState::open_with_network(
        Some(directory.path()), Some(super::DesktopNetworkConfig::local())
    ).unwrap());
    let old = state.prepare_joiner_pairing().await.unwrap();
    let session = old.attempt.session_id();
    let (done, completed) = oneshot::channel();
    old.task_registration.send(completed).unwrap();
    let worker = Arc::clone(&state);
    tokio::spawn(async move {
        let result = old.attempt.complete(old.cancel, |_| {}).await;
        worker.finish_joiner_pairing(old.attempt_id, result).await;
        let _ = done.send(());
    });
    state.cancel_joiner_pairing(&super::encode_id(session.as_bytes())).await.unwrap();
    let fresh = tokio::time::timeout(Duration::from_secs(10), state.prepare_joiner_pairing())
        .await.unwrap().unwrap();
    assert_ne!(fresh.attempt.session_id(), session);
    assert!(state.cancel_joiner_pairing(&super::encode_id(session.as_bytes())).await.is_err());
    state.discard_pairing_attempt(fresh.attempt).await;
    drop(fresh.task_registration);
    state.shutdown_network().await;
}

/// Bound on `shutdown_joiner_pairing`'s wait for a `Starting` reservation to
/// resolve (discard or restore) and notify `done`. If the `prepare_*` future
/// driving that resolution is ever dropped mid-start (its owning task
/// aborted, its command connection torn down, ...), `done` would otherwise
/// never fire and shutdown would hang forever. A real resolution is bounded
/// by `start()`'s own internal timeouts (its wait for a relay-only
/// endpoint's home relay, `hub_app::PAIRING_RELAY_ONLY_WAIT`, is the
/// largest), so this is set safely above that.
const JOINER_PAIRING_START_DRAIN_TIMEOUT: Duration =
    Duration::from_secs(hub_app::PAIRING_RELAY_ONLY_WAIT.as_secs() + 5);

#[allow(clippy::large_enum_variant)]
pub(crate) enum JoinerPairingAction {
    Snapshot {
        snapshot: AppSnapshot,
        account_ready: bool,
    },
    Started(StartedJoinerPairing),
}

pub(crate) struct StartedJoinerPairing {
    pub attempt_id: u64,
    pub attempt: JoinerPairingAttempt,
    pub cancel: oneshot::Receiver<()>,
    pub task_registration: oneshot::Sender<oneshot::Receiver<()>>,
    pub snapshot: AppSnapshot,
}

pub(super) enum JoinerPairingTaskSlot {
    Pending(oneshot::Receiver<oneshot::Receiver<()>>),
    Running(oneshot::Receiver<()>),
}

#[allow(clippy::large_enum_variant)]
pub(crate) enum JoinerPairingAttempt {
    Fresh(PendingDevicePairing),
    Recovery(Box<PendingPairingRecovery>),
    Discard {
        app: Arc<hub_app::HubApp>,
        session_id: PairingSessionId,
    },
}

impl JoinerPairingAttempt {
    fn session_id(&self) -> PairingSessionId {
        match self {
            Self::Fresh(pending) => pending.session_id(),
            Self::Recovery(pending) => pending.session_id(),
            Self::Discard { session_id, .. } => *session_id,
        }
    }

    /// Runs this attempt to completion (or, with an already-fired `cancel`,
    /// to cancellation). For `Recovery`, cancellation is destructive: it
    /// calls `request_pairing_discard` then `finish_pairing_discard` on the
    /// store, permanently marking the persisted attempt non-resumable (see
    /// `hub_app::pairing_joiner::recovery::PendingPairingRecovery::
    /// complete_until`). Only use this for a genuine cancel/discard; a
    /// stale-but-otherwise-healthy `Recovery` reservation that must stay
    /// resumable is released by simply dropping it instead (see
    /// `resolve_pairing_start`'s `Stale { destroy: false, .. }` handling).
    pub async fn complete<F>(
        self,
        cancel: oneshot::Receiver<()>,
        on_progress: F,
    ) -> Result<DevicePairingReport, JoinerPairingAttemptError>
    where
        F: FnMut(DevicePairingProgress) + Send,
    {
        let cancelled = async move {
            let _ = cancel.await;
        };
        match self {
            Self::Fresh(pending) => pending
                .complete_until(cancelled, on_progress)
                .await
                .map_err(JoinerPairingAttemptError::Fresh),
            Self::Recovery(pending) => pending
                .complete_until(cancelled, on_progress)
                .await
                .map_err(JoinerPairingAttemptError::Recovery),
            Self::Discard { app, session_id } => {
                app.store()
                    .finish_pairing_discard(session_id)
                    .await
                    .map_err(|error| {
                        JoinerPairingAttemptError::Recovery(PairingRecoveryError::Store(error))
                    })?;
                Err(JoinerPairingAttemptError::Discarded)
            }
        }
    }
}

#[allow(clippy::large_enum_variant)]
pub(super) enum JoinerPairingState {
    Idle,
    /// A fresh or recovery pairing start is in flight outside `operations`.
    /// The reservation owner (whichever `prepare_*` call installed it) has
    /// exclusive rights to transition out of this state; `cancel_joiner_pairing`
    /// and `shutdown_joiner_pairing` only ever set `cancelled`/observe `done`.
    Starting(StartingPairing),
    Active(ActivePairing),
    Recovery {
        session_id: PairingSessionId,
        stage: Option<PairingBootstrapStage>,
        reason: PairingFailureSnapshot,
    },
    DiscardRequired {
        session_id: PairingSessionId,
        discard_started: bool,
        reason: PairingFailureSnapshot,
    },
    Failed {
        session_id: PairingSessionId,
        reason: PairingFailureSnapshot,
    },
}

pub(super) struct StartingPairing {
    attempt_id: u64,
    kind: StartingKind,
    /// Set by whoever asked this reservation to stop: an explicit
    /// `cancel_joiner_pairing` call (`User`) or `shutdown_joiner_pairing`
    /// (`Shutdown`). Only meaningful for `Recovery`, where the two demand
    /// different outcomes (see `restore_state`); `Fresh` always discards
    /// destructively either way. A `User` cancel is never downgraded to
    /// `Shutdown` if shutdown also observes this reservation later.
    cancelled: Option<CancelReason>,
    done: Arc<Notify>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CancelReason {
    User,
    Shutdown,
}

pub(super) enum StartingKind {
    Fresh,
    Recovery {
        session_id: PairingSessionId,
        stage: Option<PairingBootstrapStage>,
        reason: PairingFailureSnapshot,
    },
}

impl StartingPairing {
    /// The state to restore when this reservation turns out to be stale,
    /// cancelled, or fails to start.
    ///
    /// `destroy` distinguishes the two outcomes `Recovery` can have:
    /// - `true` (an explicit user cancel, or `Fresh` unconditionally):
    ///   matches cancelling an `Active` recovery today — the persisted
    ///   attempt was (or will be) destructively discarded, so the correct
    ///   in-memory rendering is `Idle`, not a resurrected `Recovery`.
    /// - `false` (shutdown or another non-destructive reason): the
    ///   persisted attempt was left untouched (its endpoint was simply
    ///   dropped, never routed through the discard-triggering cancel path),
    ///   so the prior `Recovery` snapshot is restored exactly.
    fn restore_state(&self, destroy: bool) -> JoinerPairingState {
        match &self.kind {
            StartingKind::Fresh => JoinerPairingState::Idle,
            StartingKind::Recovery {
                session_id,
                stage,
                reason,
            } => {
                if destroy {
                    JoinerPairingState::Idle
                } else {
                    JoinerPairingState::Recovery {
                        session_id: *session_id,
                        stage: *stage,
                        reason: *reason,
                    }
                }
            }
        }
    }

    fn stale_error(&self) -> DesktopStateError {
        match &self.kind {
            StartingKind::Fresh => DesktopStateError::PairingStart,
            StartingKind::Recovery { .. } => DesktopStateError::PairingRecovery,
        }
    }
}

/// The code a waiting new device shows: the long `hubpair:` text and, UX-2, the short code
/// standing for it when one was published.
pub(super) struct ShownCode {
    pub(super) long: Zeroizing<String>,
    pub(super) short: Option<String>,
}

pub(super) struct ActivePairing {
    replaced_previous_session: bool,
    attempt_id: u64,
    session_id: PairingSessionId,
    stage: ActivePairingStage,
    pairing_code: Option<ShownCode>,
    expires_at_ms: u64,
    cancel: Option<oneshot::Sender<()>>,
    comparison: Option<hub_app::PairingComparisonHandle>,
    comparing: Option<ComparingWords>,
}

pub(super) struct ComparingWords {
    pub(super) words: [String; 4],
    pub(super) approver_account_id: String,
    pub(super) approver_display_name: Option<String>,
    pub(super) expires_at_ms: u64,
    pub(super) confirmed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActivePairingStage {
    Waiting,
    /// #79: a code-based join is delivering its offer; it shows no code.
    Connecting,
    Comparing,
    CatchingUp,
    Installing,
    Cancelling,
}

pub(crate) struct JoinerPairingCompletion {
    pub revision: u64,
    pub account_ready: bool,
}

type ActivePairingRegistration = (
    oneshot::Receiver<()>,
    oneshot::Sender<oneshot::Receiver<()>>,
    AppSnapshot,
);

/// Outcome of the final, short `operations` acquisition that resolves a
/// `Starting` reservation once its (unlocked) `start()` call returns `Ok`.
enum PairingStartOutcome {
    Committed {
        cancel: oneshot::Receiver<()>,
        task_registration: oneshot::Sender<oneshot::Receiver<()>>,
        snapshot: Box<AppSnapshot>,
    },
    /// The reservation was cancelled, shutdown began, the account left the
    /// required state, or the reservation itself could no longer be found
    /// (identity mismatch, poisoned lock) before `Active` was installed.
    /// The caller must dispose of the produced attempt — destructively
    /// (`discard_pairing_attempt`, matching today's cancel semantics) when
    /// `destroy` is `true`, or by simply dropping it (closing its endpoint
    /// without touching persisted store data) when `false` — and, if `done`
    /// is present, notify it.
    Stale {
        error: DesktopStateError,
        done: Option<Arc<Notify>>,
        destroy: bool,
    },
    /// `Active` (and the task slot) were already installed when a later,
    /// effectively-infallible step (the task-slot lock, or snapshot build)
    /// failed. This gap — the produced attempt is not discarded here either
    /// — predates this slice (the prior `activate_pairing` had the same
    /// behavior) and is left unchanged.
    CommitFailed(DesktopStateError),
}

impl DesktopState {
    pub async fn prepare_joiner_pairing(&self) -> Result<StartedJoinerPairing, DesktopStateError> {
        let replaced = self.retire_waiting_pairing().await?;
        let (attempt_id, mode, relays) = self.reserve_fresh_pairing_start().await?;
        #[cfg(test)]
        enter_network_operation_gate(&self.joiner_pairing_start_gates, |gates| {
            gates.before_network.clone()
        })
        .await;
        let start_result = PendingDevicePairing::start(Arc::clone(&self.app), mode, &relays).await;
        #[cfg(test)]
        enter_network_operation_gate(&self.joiner_pairing_start_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        match start_result {
            Ok(pending) => {
                let session_id = pending.session_id();
                let pairing_code = pending.pairing_code().map(|code| ShownCode {
                    long: Zeroizing::new(code.to_owned()),
                    short: pending.short_code(),
                });
                let expires_at_ms = pending.expires_at_ms();
                let comparison = pending.comparison();
                let attempt = JoinerPairingAttempt::Fresh(pending);
                self.finish_pairing_start(
                    attempt_id,
                    attempt,
                    session_id,
                    ActivePairingStage::Waiting,
                    pairing_code,
                    expires_at_ms,
                    replaced,
                    Some(comparison),
                )
                .await
                .map(
                    |(attempt_id, attempt, cancel, task_registration, snapshot)| {
                        StartedJoinerPairing {
                            attempt_id,
                            attempt,
                            cancel,
                            task_registration,
                            snapshot,
                        }
                    },
                )
            }
            Err(error) => {
                tracing::warn!(?error, "device pairing: the pairing did not start");
                self.restore_after_start_failure(attempt_id).await;
                Err(pairing_start_error(&error))
            }
        }
    }

    /// #79: decodes and starts the join from an existing device's `hubjoin:` code.
    pub async fn start_device_pairing_from_code(
        &self,
        pairing_code: String,
    ) -> Result<StartedJoinerPairing, DesktopStateError> {
        let mut pairing_code = Zeroizing::new(pairing_code);
        if pairing_code.len() > super::MAX_PAIRING_CODE_INPUT_BYTES {
            return Err(DesktopStateError::PairingCodeTooLong);
        }
        // UX-2: a typed short code redeems to the long code it stands for, which then pairs
        // as if pasted; the four words stay mandatory.
        if hub_app::is_pairing_short_code_text(&pairing_code) {
            pairing_code = hub_app::resolve_pairing_short_code_for_new_device(
                &self.app,
                self.connection_privacy.mode(),
                &pairing_code,
            )
            .await
            .map_err(|error| {
                super::short_code_pairing_error(&error, DesktopStateError::PairingInvitationExpired)
            })?;
        }
        let decoded =
            hub_core::pairing_code::decode_pairing_code(pairing_code.trim()).map_err(|error| {
                match error {
                    hub_core::pairing_code::PairingCodeError::Unsupported => {
                        DesktopStateError::CodeUnsupported
                    }
                    _ => DesktopStateError::InvalidPairingCode,
                }
            })?;
        match decoded {
            hub_core::pairing_code::PairingCode::Invitation(invitation) => {
                self.prepare_joiner_pairing_from_code(invitation).await
            }
            hub_core::pairing_code::PairingCode::Offer(_) => {
                Err(DesktopStateError::PairingCodeForExistingDevice)
            }
        }
    }

    /// #79: starts the join from an existing device's `hubjoin:` code.
    pub async fn prepare_joiner_pairing_from_code(
        &self,
        invitation: hub_core::pairing::PairingInvitation,
    ) -> Result<StartedJoinerPairing, DesktopStateError> {
        let replaced = self.retire_waiting_pairing().await?;
        let (attempt_id, mode, relays) = self.reserve_fresh_pairing_start().await?;
        #[cfg(test)]
        enter_network_operation_gate(&self.joiner_pairing_start_gates, |gates| {
            gates.before_network.clone()
        })
        .await;
        let start_result = PendingDevicePairing::start_from_invitation(
            Arc::clone(&self.app),
            mode,
            &relays,
            invitation,
        )
        .await;
        #[cfg(test)]
        enter_network_operation_gate(&self.joiner_pairing_start_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        match start_result {
            Ok(pending) => {
                let session_id = pending.session_id();
                let expires_at_ms = pending.expires_at_ms();
                let comparison = pending.comparison();
                let attempt = JoinerPairingAttempt::Fresh(pending);
                self.finish_pairing_start(
                    attempt_id,
                    attempt,
                    session_id,
                    ActivePairingStage::Connecting,
                    None,
                    expires_at_ms,
                    replaced,
                    Some(comparison),
                )
                .await
                .map(
                    |(attempt_id, attempt, cancel, task_registration, snapshot)| {
                        StartedJoinerPairing {
                            attempt_id,
                            attempt,
                            cancel,
                            task_registration,
                            snapshot,
                        }
                    },
                )
            }
            Err(error) => {
                tracing::warn!(?error, "device pairing: the code join did not start");
                self.restore_after_start_failure(attempt_id).await;
                Err(pairing_start_error(&error))
            }
        }
    }

    /// End an explicitly refreshed, unbound QR before reserving its replacement.
    async fn retire_waiting_pairing(&self) -> Result<bool, DesktopStateError> {
        let (attempt_id, done) = {
            let _operation = self.operations.write().await;
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(DesktopStateError::PairingStart);
            }
            self.require_uninitialized_account()?;
            let mut pairing = self
                .joiner_pairing
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            let JoinerPairingState::Active(active) = &mut *pairing else {
                return Ok(false);
            };
            if active.stage != ActivePairingStage::Waiting {
                return Err(DesktopStateError::PairingInProgress);
            }
            let mut slot = self
                .joiner_pairing_task
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            if let Some(JoinerPairingTaskSlot::Pending(receiver)) = &mut *slot {
                let done = receiver
                    .try_recv()
                    .map_err(|_| DesktopStateError::PairingInProgress)?;
                *slot = Some(JoinerPairingTaskSlot::Running(done));
            }
            if !matches!(*slot, Some(JoinerPairingTaskSlot::Running(_))) {
                return Err(DesktopStateError::PairingRecovery);
            }
            if !self
                .app
                .store()
                .discard_unbound_pairing(active.session_id)
                .map_err(|_| DesktopStateError::PairingRecovery)?
            {
                return Err(DesktopStateError::PairingRecovery);
            }
            active.pairing_code = None;
            active.stage = ActivePairingStage::Cancelling;
            if let Some(cancel) = active.cancel.take() {
                let _ = cancel.send(());
            }
            let Some(JoinerPairingTaskSlot::Running(done)) = slot.take() else {
                unreachable!()
            };
            (active.attempt_id, done)
        };
        if done.await.is_err() {
            self.finish_joiner_pairing(attempt_id, Err(JoinerPairingAttemptError::TaskFailed))
                .await;
            return Err(DesktopStateError::PairingRecovery);
        }
        Ok(true)
    }

    pub async fn prepare_pairing_recovery(
        &self,
        expected_session_id: &str,
    ) -> Result<JoinerPairingAction, DesktopStateError> {
        let expected = discard::parse_session_id(expected_session_id)?;
        let (attempt_id, mode, relays) = self
            .reserve_recovery_pairing_start(expected)
            .await
            .inspect_err(|error| tracing::info!(?error, "device pairing: resume refused"))?;
        #[cfg(test)]
        enter_network_operation_gate(&self.joiner_pairing_start_gates, |gates| {
            gates.before_network.clone()
        })
        .await;
        let start_result =
            PendingPairingRecovery::start(Arc::clone(&self.app), mode, expected, &relays).await;
        #[cfg(test)]
        enter_network_operation_gate(&self.joiner_pairing_start_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        match start_result {
            Ok(pending) => {
                let session_id = pending.session_id();
                let attempt = JoinerPairingAttempt::Recovery(Box::new(pending));
                self.finish_pairing_start(
                    attempt_id,
                    attempt,
                    session_id,
                    ActivePairingStage::CatchingUp,
                    None,
                    0,
                    false,
                    None,
                )
                .await
                .map(
                    |(attempt_id, attempt, cancel, task_registration, snapshot)| {
                        JoinerPairingAction::Started(StartedJoinerPairing {
                            attempt_id,
                            attempt,
                            cancel,
                            task_registration,
                            snapshot,
                        })
                    },
                )
            }
            Err(PairingRecoveryError::AlreadyReady) => {
                self.finish_recovery_already_ready(attempt_id).await
            }
            Err(PairingRecoveryError::NetworkNotReady) => {
                tracing::info!("device pairing: resume refused, the network is not ready");
                self.restore_after_start_failure(attempt_id).await;
                Err(DesktopStateError::PairingNetworkNotReady)
            }
            Err(error) => {
                tracing::info!(?error, "device pairing: resume refused");
                self.restore_after_start_failure(attempt_id).await;
                Err(DesktopStateError::PairingRecovery)
            }
        }
    }

    /// Installs a `Starting(Fresh)` reservation under a short `operations`
    /// acquisition, performing every check `prepare_joiner_pairing` performed
    /// before starting the endpoint today (uninitialized account, no other
    /// pairing in progress, no orphaned task, the connection privacy mode).
    /// `operations` is released as soon as this returns.
    async fn reserve_fresh_pairing_start(
        &self,
    ) -> Result<(u64, EndpointMode, RelayChoice), DesktopStateError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PairingStart);
        }
        // The device's connection privacy choice, also while the network is unconfigured:
        // a Private choice pairs relay-only (R7-4).
        let mode = self.connection_privacy.mode();
        let _operation = self.operations.write().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PairingStart);
        }
        self.require_uninitialized_account()?;
        // An account create/import that installed its own reservation first
        // (see `reserve_account_lifecycle`) takes priority; report the same
        // `AccountExists` its commit will produce rather than racing it.
        self.require_account_lifecycle_idle()?;
        self.require_fresh_pairing_allowed()?;
        self.reap_pairing_task().await?;
        let relays = self.relay_settings.choice();
        let attempt_id = self.next_pairing_attempt.fetch_add(1, Ordering::AcqRel) + 1;
        let mut pairing = self
            .joiner_pairing
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        *pairing = JoinerPairingState::Starting(StartingPairing {
            attempt_id,
            kind: StartingKind::Fresh,
            cancelled: None,
            done: Arc::new(Notify::new()),
        });
        Ok((attempt_id, mode, relays))
    }

    /// Installs a `Starting(Recovery { .. })` reservation under a short
    /// `operations` acquisition, capturing the prior `Recovery` snapshot
    /// fields so a stale/cancelled/failed start can restore them exactly.
    async fn reserve_recovery_pairing_start(
        &self,
        expected: PairingSessionId,
    ) -> Result<(u64, EndpointMode, RelayChoice), DesktopStateError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PairingRecovery);
        }
        // The device's connection privacy choice, also while the network is unconfigured:
        // a Private choice pairs relay-only (R7-4).
        let mode = self.connection_privacy.mode();
        let _operation = self.operations.write().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PairingRecovery);
        }
        self.require_uninitialized_account()?;
        // See `reserve_fresh_pairing_start`: an in-flight account create/
        // import wins over a recovery start too.
        self.require_account_lifecycle_idle()?;
        self.reap_pairing_task().await?;
        let relays = self.relay_settings.choice();
        let attempt_id = self.next_pairing_attempt.fetch_add(1, Ordering::AcqRel) + 1;
        let mut pairing = self
            .joiner_pairing
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let (stage, reason) = match &*pairing {
            JoinerPairingState::Recovery {
                session_id,
                stage,
                reason,
            } if *session_id == expected => (*stage, *reason),
            JoinerPairingState::Active(_) | JoinerPairingState::Starting(_) => {
                return Err(DesktopStateError::PairingInProgress);
            }
            _ => return Err(DesktopStateError::PairingNotActive),
        };
        *pairing = JoinerPairingState::Starting(StartingPairing {
            attempt_id,
            kind: StartingKind::Recovery {
                session_id: expected,
                stage,
                reason,
            },
            cancelled: None,
            done: Arc::new(Notify::new()),
        });
        Ok((attempt_id, mode, relays))
    }

    /// Final short `operations` + joiner-pairing-state acquisition that
    /// resolves a `Starting` reservation once its `start()` call returned
    /// `Ok`. Revalidates shutdown, cancellation, the reservation's identity,
    /// and the account state; on success installs `Active` (via
    /// `install_active_pairing`, the same routine the orphan-discard path
    /// uses) and hands the caller back everything needed to build a
    /// `StartedJoinerPairing`, or disposes of the produced `attempt` itself
    /// when the reservation turned out stale.
    #[allow(clippy::too_many_arguments)]
    async fn finish_pairing_start(
        &self,
        attempt_id: u64,
        attempt: JoinerPairingAttempt,
        session_id: PairingSessionId,
        stage: ActivePairingStage,
        pairing_code: Option<ShownCode>,
        expires_at_ms: u64,
        replaced: bool,
        comparison: Option<hub_app::PairingComparisonHandle>,
    ) -> Result<
        (
            u64,
            JoinerPairingAttempt,
            oneshot::Receiver<()>,
            oneshot::Sender<oneshot::Receiver<()>>,
            AppSnapshot,
        ),
        DesktopStateError,
    > {
        match self
            .resolve_pairing_start(
                attempt_id,
                session_id,
                stage,
                pairing_code,
                expires_at_ms,
                replaced,
                comparison,
            )
            .await
        {
            PairingStartOutcome::Committed {
                cancel,
                task_registration,
                snapshot,
            } => Ok((attempt_id, attempt, cancel, task_registration, *snapshot)),
            PairingStartOutcome::Stale {
                error,
                done,
                destroy,
            } => {
                if destroy {
                    self.discard_pairing_attempt(attempt).await;
                } else {
                    // Preserve the persisted resumable attempt: release the
                    // endpoint via `Drop` only, never through
                    // `complete_until`'s cancel path (which would call
                    // `request_pairing_discard` and permanently mark the
                    // attempt non-resumable).
                    drop(attempt);
                }
                if let Some(done) = done {
                    done.notify_one();
                }
                Err(error)
            }
            PairingStartOutcome::CommitFailed(error) => Err(error),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_pairing_start(
        &self,
        attempt_id: u64,
        session_id: PairingSessionId,
        stage: ActivePairingStage,
        pairing_code: Option<ShownCode>,
        expires_at_ms: u64,
        replaced: bool,
        comparison: Option<hub_app::PairingComparisonHandle>,
    ) -> PairingStartOutcome {
        let _operation = self.operations.write().await;
        let shutting_down = self.shutting_down.load(Ordering::Acquire);
        let account_check = self.require_uninitialized_account();
        let mut pairing = match self.joiner_pairing.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return PairingStartOutcome::Stale {
                    error: DesktopStateError::StateUnavailable,
                    done: None,
                    destroy: true,
                };
            }
        };
        let (done, is_reservation_stale, destroy, restore, stale_error) = match &*pairing {
            JoinerPairingState::Starting(starting) if starting.attempt_id == attempt_id => {
                let is_fresh = matches!(starting.kind, StartingKind::Fresh);
                let destroy = is_fresh || starting.cancelled == Some(CancelReason::User);
                (
                    Arc::clone(&starting.done),
                    starting.cancelled.is_some(),
                    destroy,
                    starting.restore_state(destroy),
                    starting.stale_error(),
                )
            }
            _ => {
                // Not (or no longer) ours to resolve: something else already
                // replaced this reservation, or the lock's contents cannot
                // be trusted. Nothing to restore — just let the caller
                // dispose of the produced attempt.
                return PairingStartOutcome::Stale {
                    error: DesktopStateError::StateUnavailable,
                    done: None,
                    destroy: true,
                };
            }
        };
        if shutting_down || is_reservation_stale || account_check.is_err() {
            *pairing = restore;
            drop(pairing);
            // A user-cancelled recovery now renders `Idle` instead of the
            // `Recovery` fields the cancel snapshot still showed; publish a
            // new revision so the failed command's emitted revision reaches it.
            self.revision.fetch_add(1, Ordering::AcqRel);
            let error = account_check.err().unwrap_or(stale_error);
            return PairingStartOutcome::Stale {
                error,
                done: Some(done),
                destroy,
            };
        }
        let account = account_check.expect("checked above");
        drop(pairing);
        match self.install_active_pairing(
            attempt_id,
            session_id,
            stage,
            pairing_code,
            expires_at_ms,
            replaced,
            comparison,
            account,
        ) {
            Ok((cancel, task_registration, snapshot)) => PairingStartOutcome::Committed {
                cancel,
                task_registration,
                snapshot: Box::new(snapshot),
            },
            Err(error) => PairingStartOutcome::CommitFailed(error),
        }
    }

    /// Restores the prior state for a reservation whose `start()` call
    /// itself returned an error (nothing was produced to discard, so this is
    /// always non-destructive) and wakes anyone (shutdown) waiting on `done`.
    async fn restore_after_start_failure(&self, attempt_id: u64) {
        let _operation = self.operations.write().await;
        let done = {
            let mut pairing = match self.joiner_pairing.lock() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            let JoinerPairingState::Starting(starting) = &*pairing else {
                return;
            };
            if starting.attempt_id != attempt_id {
                return;
            }
            let done = Arc::clone(&starting.done);
            *pairing = starting.restore_state(false);
            done
        };
        done.notify_one();
    }

    /// Handles `PendingPairingRecovery::start` reporting `AlreadyReady`: the
    /// identity finalization it already performed in the store is durable
    /// regardless of this reservation's fate (no endpoint was ever bound on
    /// this path, so there is nothing to discard either way), so
    /// `finish_ready_pairing` runs unconditionally; a stale/cancelled
    /// reservation still reports the stale error to this call's own caller.
    async fn finish_recovery_already_ready(
        &self,
        attempt_id: u64,
    ) -> Result<JoinerPairingAction, DesktopStateError> {
        let _operation = self.operations.write().await;
        let (stale, done) = {
            let mut pairing = self
                .joiner_pairing
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            let JoinerPairingState::Starting(starting) = &*pairing else {
                return Err(DesktopStateError::StateUnavailable);
            };
            if starting.attempt_id != attempt_id {
                return Err(DesktopStateError::StateUnavailable);
            }
            let done = Arc::clone(&starting.done);
            let stale = self.shutting_down.load(Ordering::Acquire) || starting.cancelled.is_some();
            *pairing = starting.restore_state(false);
            (stale, done)
        };
        let outcome = self.finish_ready_pairing();
        done.notify_one();
        if stale {
            outcome.and(Err(DesktopStateError::PairingRecovery))
        } else {
            outcome
        }
    }

    /// Discards a produced-but-stale `PendingDevicePairing`/
    /// `PendingPairingRecovery` through its own normal cancel/discard path:
    /// an already-fired cancel wins the race inside `complete_until`, which
    /// closes the pairing endpoint and discards the staged store data. Only
    /// use this when that destructive outcome is intended (see
    /// `JoinerPairingAttempt::complete`'s doc comment).
    async fn discard_pairing_attempt(&self, attempt: JoinerPairingAttempt) {
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let _ = cancel_tx.send(());
        // Boxed: inline, the whole pairing completion would sit in every pairing start future.
        let _ = Box::pin(attempt.complete(cancel_rx, |_| {})).await;
    }

    /// Directly installs an `Active` pairing attempt without going through a
    /// `Starting` reservation. Used only by the orphan-discard path
    /// (`cancel_joiner_pairing`'s `JoinerPairingAttempt::Discard` case),
    /// which just replays a local store discard and never binds a network
    /// endpoint, so it does not need the release-`operations`-around-the-
    /// slow-work treatment `resolve_pairing_start` provides. Shares
    /// `install_active_pairing` with the reservation-commit path so the
    /// install sequence (state + task slot + revision + snapshot) exists in
    /// exactly one place.
    fn activate_pairing(
        &self,
        account: StartupAccount,
        attempt: JoinerPairingAttempt,
        pairing_code: Option<ShownCode>,
        expires_at_ms: u64,
        stage: ActivePairingStage,
    ) -> Result<StartedJoinerPairing, DesktopStateError> {
        let attempt_id = self.next_pairing_attempt.fetch_add(1, Ordering::AcqRel) + 1;
        let session_id = attempt.session_id();
        let (cancel, task_registration, snapshot) = self.install_active_pairing(
            attempt_id,
            session_id,
            stage,
            pairing_code,
            expires_at_ms,
            false,
            None,
            account,
        )?;
        Ok(StartedJoinerPairing {
            attempt_id,
            attempt,
            cancel,
            task_registration,
            snapshot,
        })
    }

    /// Installs `Active` plus the pending task slot for `attempt_id` and
    /// builds the resulting snapshot, re-checking `shutting_down` under the
    /// same lock acquisition (matching the check the prior `activate_pairing`
    /// made). Shared by `resolve_pairing_start`'s commit path and
    /// `activate_pairing`; neither path discards its `attempt` if this
    /// fails, since by then `Active` may already be installed (see
    /// `PairingStartOutcome::CommitFailed`'s doc comment).
    #[expect(
        clippy::too_many_arguments,
        reason = "The same lock binds the active attempt, session, stage, expiry and installed startup account."
    )]
    fn install_active_pairing(
        &self,
        attempt_id: u64,
        session_id: PairingSessionId,
        stage: ActivePairingStage,
        pairing_code: Option<ShownCode>,
        expires_at_ms: u64,
        replaced: bool,
        comparison: Option<hub_app::PairingComparisonHandle>,
        account: StartupAccount,
    ) -> Result<ActivePairingRegistration, DesktopStateError> {
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let (task_tx, task_rx) = oneshot::channel();
        {
            let mut pairing = self
                .joiner_pairing
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            let mut task_slot = self
                .joiner_pairing_task
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(DesktopStateError::PairingStart);
            }
            *pairing = JoinerPairingState::Active(ActivePairing {
                replaced_previous_session: replaced,
                attempt_id,
                session_id,
                stage,
                pairing_code,
                expires_at_ms,
                cancel: Some(cancel_tx),
                comparison,
                comparing: None,
            });
            *task_slot = Some(JoinerPairingTaskSlot::Pending(task_rx));
        }
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        let snapshot = self.snapshot_for(account, revision)?;
        Ok((cancel_rx, task_tx, snapshot))
    }

    pub fn update_joiner_pairing_progress(
        &self,
        attempt_id: u64,
        progress: DevicePairingProgress,
    ) -> Option<u64> {
        let mut pairing = self.joiner_pairing.lock().ok()?;
        let JoinerPairingState::Active(active) = &mut *pairing else {
            return None;
        };
        if active.attempt_id != attempt_id || active.stage == ActivePairingStage::Cancelling {
            return None;
        }
        match progress {
            DevicePairingProgress::ReachingApprover => {
                active.pairing_code = None;
                active.stage = ActivePairingStage::Connecting;
            }
            DevicePairingProgress::ComparingWords(prompt) => {
                active.pairing_code = None;
                active.stage = ActivePairingStage::Comparing;
                active.comparing = Some(ComparingWords {
                    words: prompt.words.map(str::to_owned),
                    approver_account_id: super::encode_id(prompt.account_id.as_bytes()),
                    approver_display_name: prompt
                        .display_name
                        .as_ref()
                        .map(|name| name.as_str().to_owned()),
                    expires_at_ms: super::now_ms().saturating_add(
                        u64::try_from(prompt.expires_in.as_millis()).unwrap_or(u64::MAX),
                    ),
                    confirmed: false,
                });
            }
            DevicePairingProgress::WordsConfirmed => {
                if let Some(comparing) = active.comparing.as_mut() {
                    comparing.confirmed = true;
                }
            }
            DevicePairingProgress::CatchingUp => {
                active.comparing = None;
                active.stage = ActivePairingStage::CatchingUp;
            }
            DevicePairingProgress::Installing => {
                active.comparing = None;
                active.stage = ActivePairingStage::Installing;
            }
        }
        Some(self.revision.fetch_add(1, Ordering::AcqRel) + 1)
    }

    /// Answers the joiner's words when `session_id` is its live comparison.
    pub(super) fn answer_joiner_pairing_words(
        &self,
        session_id: PairingSessionId,
        decision: hub_app::PairingComparisonDecision,
    ) -> Result<bool, DesktopStateError> {
        let mut pairing = self
            .joiner_pairing
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let JoinerPairingState::Active(active) = &mut *pairing else {
            return Ok(false);
        };
        if active.session_id != session_id {
            return Ok(false);
        }
        let Some(comparison) = active.comparison.as_ref() else {
            return Ok(false);
        };
        comparison
            .answer(decision)
            .map_err(|_| DesktopStateError::PairingNotActive)?;
        if let Some(comparing) = active.comparing.as_mut() {
            comparing.confirmed = decision == hub_app::PairingComparisonDecision::Match;
        }
        self.revision.fetch_add(1, Ordering::AcqRel);
        Ok(true)
    }

    /// Cancels/interrupts whatever the joiner pairing subsystem is doing and
    /// waits for it to finish. Returns `false` if a `Starting` reservation
    /// failed to resolve (and notify `done`) within
    /// `JOINER_PAIRING_START_DRAIN_TIMEOUT` — e.g. because the `prepare_*`
    /// future driving it was dropped mid-start — so the caller can record
    /// that shutdown was not clean instead of hanging forever.
    pub async fn shutdown_joiner_pairing(&self) -> bool {
        let starting_done = self.joiner_pairing.lock().ok().and_then(|mut pairing| {
            match &mut *pairing {
                JoinerPairingState::Active(active) => {
                    if let Some(cancel) = active.cancel.take() {
                        let _ = cancel.send(());
                    }
                    active.pairing_code = None;
                    active.stage = ActivePairingStage::Cancelling;
                    None
                }
                JoinerPairingState::Starting(starting) => {
                    // A prior explicit user cancel is never downgraded.
                    starting.cancelled.get_or_insert(CancelReason::Shutdown);
                    Some(Arc::clone(&starting.done))
                }
                _ => None,
            }
        });
        let mut drained_cleanly = true;
        if let Some(done) = starting_done {
            drained_cleanly =
                tokio::time::timeout(JOINER_PAIRING_START_DRAIN_TIMEOUT, done.notified())
                    .await
                    .is_ok();
        }
        let slot = self
            .joiner_pairing_task
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let done = match slot {
            Some(JoinerPairingTaskSlot::Pending(receiver)) => receiver.await.ok(),
            Some(JoinerPairingTaskSlot::Running(done)) => Some(done),
            None => None,
        };
        if let Some(done) = done {
            let _ = done.await;
        }
        drained_cleanly
    }

    #[cfg(any(feature = "swarm-hooks", all(test, windows)))]
    pub(crate) fn pairing_attempt_stopped(&self) -> bool {
        let Ok(pairing) = self.joiner_pairing.lock() else {
            return false;
        };
        matches!(
            *pairing,
            JoinerPairingState::Recovery { .. }
                | JoinerPairingState::DiscardRequired { .. }
                | JoinerPairingState::Failed { .. }
        )
    }

    pub(super) fn joiner_pairing_snapshot(
        &self,
    ) -> Result<Option<JoinerPairingSnapshot>, DesktopStateError> {
        self.joiner_pairing
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)
            .map(|pairing| pairing.snapshot())
    }

    pub(super) fn require_joiner_pairing_inactive(&self) -> Result<(), DesktopStateError> {
        match *self
            .joiner_pairing
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?
        {
            JoinerPairingState::Idle | JoinerPairingState::Failed { .. } => Ok(()),
            JoinerPairingState::Starting(_) | JoinerPairingState::Active(_) => {
                Err(DesktopStateError::PairingInProgress)
            }
            JoinerPairingState::Recovery { .. } | JoinerPairingState::DiscardRequired { .. } => {
                Err(DesktopStateError::PairingRecovery)
            }
        }
    }

    fn require_uninitialized_account(&self) -> Result<StartupAccount, DesktopStateError> {
        let account = *self.account.lock_unpoisoned();
        if matches!(account, StartupAccount::Uninitialized) {
            Ok(account)
        } else {
            Err(DesktopStateError::AccountExists)
        }
    }

    fn require_fresh_pairing_allowed(&self) -> Result<(), DesktopStateError> {
        match *self
            .joiner_pairing
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?
        {
            JoinerPairingState::Idle | JoinerPairingState::Failed { .. } => Ok(()),
            JoinerPairingState::Starting(_) | JoinerPairingState::Active(_) => {
                Err(DesktopStateError::PairingInProgress)
            }
            JoinerPairingState::Recovery { .. } | JoinerPairingState::DiscardRequired { .. } => {
                Err(DesktopStateError::PairingRecovery)
            }
        }
    }

    async fn reap_pairing_task(&self) -> Result<(), DesktopStateError> {
        let mut slot = self
            .joiner_pairing_task
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        match slot.take() {
            Some(JoinerPairingTaskSlot::Pending(mut receiver)) => match receiver.try_recv() {
                Ok(done) => {
                    let mut done = done;
                    if task_running(&mut done) {
                        *slot = Some(JoinerPairingTaskSlot::Running(done));
                        Err(DesktopStateError::PairingInProgress)
                    } else {
                        Ok(())
                    }
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                    *slot = Some(JoinerPairingTaskSlot::Pending(receiver));
                    Err(DesktopStateError::PairingInProgress)
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => Ok(()),
            },
            Some(JoinerPairingTaskSlot::Running(done)) => {
                let mut done = done;
                if task_running(&mut done) {
                    *slot = Some(JoinerPairingTaskSlot::Running(done));
                    Err(DesktopStateError::PairingInProgress)
                } else {
                    Ok(())
                }
            }
            None => Ok(()),
        }
    }
}

/// What a fresh pairing start that failed in `PendingDevicePairing::start`
/// reports: a network with no route for the code yet is its own retryable
/// `PairingNetworkNotReady`, never the generic `PairingStart` (swarm chaos
/// run 2026-10-14 reported a relay-only joiner's missing home relay as an
/// invalid pairing code).
/// Whether the task that owns `done` has not ended yet.
fn task_running(done: &mut tokio::sync::oneshot::Receiver<()>) -> bool {
    matches!(
        done.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    )
}

fn pairing_start_error(error: &DevicePairingError) -> DesktopStateError {
    match error {
        DevicePairingError::NetworkNotReady => DesktopStateError::PairingNetworkNotReady,
        DevicePairingError::InvitationExpired => DesktopStateError::PairingInvitationExpired,
        DevicePairingError::ClockSkew => DesktopStateError::PairingClockSkew,
        _ => DesktopStateError::PairingStart,
    }
}

#[derive(Debug)]
pub(crate) enum JoinerPairingAttemptError {
    Fresh(DevicePairingError),
    Recovery(PairingRecoveryError),
    TaskFailed,
    Discarded,
}

impl JoinerPairingAttemptError {
    fn is_cancelled(&self) -> bool {
        matches!(
            self,
            Self::Fresh(DevicePairingError::Cancelled)
                | Self::Recovery(PairingRecoveryError::Cancelled)
                | Self::Discarded
        )
    }

    fn failure(&self) -> PairingFailureSnapshot {
        match self {
            Self::Fresh(DevicePairingError::Timeout) => PairingFailureSnapshot::TimedOut,
            Self::Fresh(DevicePairingError::DeviceLimitReached) => {
                PairingFailureSnapshot::DeviceLimit
            }
            Self::Fresh(DevicePairingError::ComparisonMismatch) => {
                PairingFailureSnapshot::WordsMismatch
            }
            Self::Fresh(DevicePairingError::ComparisonRejected) => {
                PairingFailureSnapshot::WordsRejected
            }
            Self::Fresh(DevicePairingError::KeystoreUnavailable) => {
                PairingFailureSnapshot::KeystoreUnavailable
            }
            Self::Fresh(DevicePairingError::ComparisonTimedOut) => {
                PairingFailureSnapshot::WordsTimedOut
            }
            Self::Fresh(DevicePairingError::InvitationEnded) => {
                PairingFailureSnapshot::InvitationEnded
            }
            Self::Fresh(DevicePairingError::InvitationExpired) => {
                PairingFailureSnapshot::InvitationExpired
            }
            Self::Fresh(DevicePairingError::InvitationUnreachable) => {
                PairingFailureSnapshot::InvitationUnreachable
            }
            Self::Fresh(DevicePairingError::DeviceCatalog(error))
                if error.source_is_unavailable() =>
            {
                PairingFailureSnapshot::SourceUnavailable
            }
            Self::Fresh(DevicePairingError::CatchUp(error)) if error.history_is_unavailable() => {
                PairingFailureSnapshot::SourceUnavailable
            }
            Self::Recovery(
                PairingRecoveryError::SourceUnavailable(_) | PairingRecoveryError::NoSource,
            ) => PairingFailureSnapshot::SourceUnavailable,
            // SW-17: a fresh session that finished through recovery fails as recovery does.
            Self::Fresh(DevicePairingError::Recovery(error))
                if matches!(
                    **error,
                    PairingRecoveryError::SourceUnavailable(_) | PairingRecoveryError::NoSource
                ) =>
            {
                PairingFailureSnapshot::SourceUnavailable
            }
            Self::Fresh(DevicePairingError::CatchUp(error)) if error.sync_was_refused() => {
                PairingFailureSnapshot::SyncRefused
            }
            Self::Recovery(PairingRecoveryError::CatchUp(error)) if error.sync_was_refused() => {
                PairingFailureSnapshot::SyncRefused
            }
            Self::Fresh(DevicePairingError::Recovery(error))
                if matches!(
                    &**error,
                    PairingRecoveryError::CatchUp(error) if error.sync_was_refused()
                ) =>
            {
                PairingFailureSnapshot::SyncRefused
            }
            _ => PairingFailureSnapshot::Failed,
        }
    }
}
