use std::{fmt, sync::atomic::Ordering};

use hub_app::{
    DevicePairingError, DevicePairingProgress, DevicePairingReport, PairingRecoveryError,
    PairingRecoveryStatus, PendingDevicePairing, PendingPairingRecovery,
};
use hub_store::PairingBootstrapStage;
use serde::{Serialize, Serializer};
use tokio::{sync::oneshot, task::JoinHandle};
use zeroize::Zeroizing;

use super::{AppSnapshot, DesktopState, DesktopStateError, StartupAccount};

pub(crate) struct StartedJoinerPairing {
    pub attempt_id: u64,
    pub attempt: JoinerPairingAttempt,
    pub cancel: oneshot::Receiver<()>,
    pub task_registration: oneshot::Sender<JoinHandle<()>>,
    pub snapshot: AppSnapshot,
}

pub(super) enum JoinerPairingTaskSlot {
    Pending(oneshot::Receiver<JoinHandle<()>>),
    Running(JoinHandle<()>),
}

pub(crate) enum JoinerPairingAttempt {
    Fresh(PendingDevicePairing),
    Recovery(Box<PendingPairingRecovery>),
}

impl JoinerPairingAttempt {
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
        }
    }
}

pub(super) enum JoinerPairingState {
    Idle,
    Active(ActivePairing),
    Recovery {
        stage: Option<PairingBootstrapStage>,
        reason: PairingFailureSnapshot,
    },
    Failed(PairingFailureSnapshot),
}

impl JoinerPairingState {
    pub(super) fn from_recovery(status: Option<PairingRecoveryStatus>) -> Self {
        match status {
            Some(status) => Self::Recovery {
                stage: status.stage,
                reason: if status.stage == Some(PairingBootstrapStage::HistoryUnavailable) {
                    PairingFailureSnapshot::SourceUnavailable
                } else {
                    PairingFailureSnapshot::Interrupted
                },
            },
            None => Self::Idle,
        }
    }

    fn snapshot(&self) -> Option<JoinerPairingSnapshot> {
        match self {
            Self::Idle => None,
            Self::Active(active) => Some(match active.stage {
                ActivePairingStage::Waiting => JoinerPairingSnapshot::Waiting {
                    pairing_code: active
                        .pairing_code
                        .as_ref()
                        .expect("waiting pairing retains its in-memory code")
                        .clone(),
                    expires_at_ms: active.expires_at_ms,
                },
                ActivePairingStage::CatchingUp => JoinerPairingSnapshot::CatchingUp,
                ActivePairingStage::Installing => JoinerPairingSnapshot::Installing,
                ActivePairingStage::Cancelling => JoinerPairingSnapshot::Cancelling,
            }),
            Self::Recovery { stage, reason } => Some(JoinerPairingSnapshot::Recovery {
                history_unavailable: *stage == Some(PairingBootstrapStage::HistoryUnavailable),
                reason: *reason,
            }),
            Self::Failed(reason) => Some(JoinerPairingSnapshot::Failed { reason: *reason }),
        }
    }
}

pub(super) struct ActivePairing {
    attempt_id: u64,
    stage: ActivePairingStage,
    pairing_code: Option<Zeroizing<String>>,
    expires_at_ms: u64,
    cancel: Option<oneshot::Sender<()>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActivePairingStage {
    Waiting,
    CatchingUp,
    Installing,
    Cancelling,
}

#[derive(Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(super) enum JoinerPairingSnapshot {
    Waiting {
        #[serde(serialize_with = "serialize_pairing_code")]
        pairing_code: Zeroizing<String>,
        expires_at_ms: u64,
    },
    CatchingUp,
    Installing,
    Cancelling,
    Recovery {
        history_unavailable: bool,
        reason: PairingFailureSnapshot,
    },
    Failed {
        reason: PairingFailureSnapshot,
    },
}

impl fmt::Debug for JoinerPairingSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Waiting { expires_at_ms, .. } => formatter
                .debug_struct("Waiting")
                .field("pairing_code", &"[REDACTED]")
                .field("expires_at_ms", expires_at_ms)
                .finish(),
            Self::CatchingUp => formatter.write_str("CatchingUp"),
            Self::Installing => formatter.write_str("Installing"),
            Self::Cancelling => formatter.write_str("Cancelling"),
            Self::Recovery {
                history_unavailable,
                reason,
            } => formatter
                .debug_struct("Recovery")
                .field("history_unavailable", history_unavailable)
                .field("reason", reason)
                .finish(),
            Self::Failed { reason } => formatter
                .debug_struct("Failed")
                .field("reason", reason)
                .finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PairingFailureSnapshot {
    TimedOut,
    SourceUnavailable,
    Interrupted,
    Failed,
}

pub(crate) struct JoinerPairingCompletion {
    pub revision: u64,
    pub account_ready: bool,
}

impl DesktopState {
    pub async fn prepare_joiner_pairing(&self) -> Result<StartedJoinerPairing, DesktopStateError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PairingStart);
        }
        let _operation = self.operations.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PairingStart);
        }
        let account = self.require_uninitialized_account()?;
        self.require_fresh_pairing_allowed()?;
        self.reap_pairing_task().await?;
        let mode = self.network.lock().await.endpoint_mode();
        let pending = PendingDevicePairing::start(std::sync::Arc::clone(&self.app), mode)
            .await
            .map_err(|_| DesktopStateError::PairingStart)?;
        let pairing_code = Zeroizing::new(pending.pairing_code().to_owned());
        let expires_at_ms = pending.expires_at_ms();
        self.activate_pairing(
            account,
            JoinerPairingAttempt::Fresh(pending),
            Some(pairing_code),
            expires_at_ms,
            ActivePairingStage::Waiting,
        )
    }

    pub async fn prepare_pairing_recovery(
        &self,
    ) -> Result<StartedJoinerPairing, DesktopStateError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PairingRecovery);
        }
        let _operation = self.operations.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PairingRecovery);
        }
        let account = self.require_uninitialized_account()?;
        {
            let pairing = self
                .joiner_pairing
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            match *pairing {
                JoinerPairingState::Recovery { .. } => {}
                JoinerPairingState::Active(_) => {
                    return Err(DesktopStateError::PairingInProgress);
                }
                _ => return Err(DesktopStateError::PairingNotActive),
            }
        }
        self.reap_pairing_task().await?;
        let mode = self.network.lock().await.endpoint_mode();
        let pending = PendingPairingRecovery::start(std::sync::Arc::clone(&self.app), mode)
            .await
            .map_err(|_| DesktopStateError::PairingRecovery)?;
        self.activate_pairing(
            account,
            JoinerPairingAttempt::Recovery(Box::new(pending)),
            None,
            0,
            ActivePairingStage::CatchingUp,
        )
    }

    fn activate_pairing(
        &self,
        account: StartupAccount,
        attempt: JoinerPairingAttempt,
        pairing_code: Option<Zeroizing<String>>,
        expires_at_ms: u64,
        stage: ActivePairingStage,
    ) -> Result<StartedJoinerPairing, DesktopStateError> {
        let attempt_id = self.next_pairing_attempt.fetch_add(1, Ordering::AcqRel) + 1;
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let (task_tx, task_rx) = oneshot::channel();
        *self
            .joiner_pairing
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)? =
            JoinerPairingState::Active(ActivePairing {
                attempt_id,
                stage,
                pairing_code,
                expires_at_ms,
                cancel: Some(cancel_tx),
            });
        *self
            .joiner_pairing_task
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)? =
            Some(JoinerPairingTaskSlot::Pending(task_rx));
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        let snapshot = self.build_snapshot(account, revision)?;
        Ok(StartedJoinerPairing {
            attempt_id,
            attempt,
            cancel: cancel_rx,
            task_registration: task_tx,
            snapshot,
        })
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
        active.pairing_code = None;
        active.stage = match progress {
            DevicePairingProgress::CatchingUp => ActivePairingStage::CatchingUp,
            DevicePairingProgress::Installing => ActivePairingStage::Installing,
        };
        Some(self.revision.fetch_add(1, Ordering::AcqRel) + 1)
    }

    pub async fn finish_joiner_pairing(
        &self,
        attempt_id: u64,
        result: Result<DevicePairingReport, JoinerPairingAttemptError>,
    ) -> Option<JoinerPairingCompletion> {
        let _operation = self.operations.lock().await;
        let mut account = self.account.lock().ok()?;
        let mut pairing = self.joiner_pairing.lock().ok()?;
        let JoinerPairingState::Active(active) = &*pairing else {
            return None;
        };
        if active.attempt_id != attempt_id {
            return None;
        }

        let mut account_ready = false;
        let durable_identity = self.app.store().local_identity().ok().flatten();
        if let Some(identity) = durable_identity {
            match self.app.activate_local_account() {
                Ok(Some(identity)) => {
                    *account = StartupAccount::Ready(identity);
                    *pairing = JoinerPairingState::Idle;
                    account_ready = true;
                }
                _ => {
                    *account = StartupAccount::RecoveryRequired(Some(identity));
                    *pairing = JoinerPairingState::Idle;
                }
            }
        } else if let Ok(Some(recovery)) = self.app.pairing_recovery_status() {
            *pairing = JoinerPairingState::Recovery {
                stage: recovery.stage,
                reason: result
                    .as_ref()
                    .err()
                    .map_or(PairingFailureSnapshot::Interrupted, |error| error.failure()),
            };
        } else if result
            .as_ref()
            .is_err_and(JoinerPairingAttemptError::is_cancelled)
        {
            *pairing = JoinerPairingState::Idle;
        } else {
            *pairing = JoinerPairingState::Failed(
                result
                    .as_ref()
                    .err()
                    .map_or(PairingFailureSnapshot::Failed, |error| error.failure()),
            );
        }
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Some(JoinerPairingCompletion {
            revision,
            account_ready,
        })
    }

    pub async fn cancel_joiner_pairing(&self) -> Result<AppSnapshot, DesktopStateError> {
        let _operation = self.operations.lock().await;
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let mut pairing = self
            .joiner_pairing
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let JoinerPairingState::Active(active) = &mut *pairing else {
            return Err(DesktopStateError::PairingNotActive);
        };
        if active.stage != ActivePairingStage::Cancelling {
            if let Some(cancel) = active.cancel.take() {
                let _ = cancel.send(());
            }
            active.pairing_code = None;
            active.stage = ActivePairingStage::Cancelling;
        }
        drop(pairing);
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.build_snapshot(account, revision)
    }

    pub async fn shutdown_joiner_pairing(&self) {
        if let Ok(mut pairing) = self.joiner_pairing.lock()
            && let JoinerPairingState::Active(active) = &mut *pairing
        {
            if let Some(cancel) = active.cancel.take() {
                let _ = cancel.send(());
            }
            active.pairing_code = None;
            active.stage = ActivePairingStage::Cancelling;
        }
        let slot = self
            .joiner_pairing_task
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let task = match slot {
            Some(JoinerPairingTaskSlot::Pending(receiver)) => receiver.await.ok(),
            Some(JoinerPairingTaskSlot::Running(task)) => Some(task),
            None => None,
        };
        if let Some(task) = task {
            let _ = task.await;
        }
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
            JoinerPairingState::Idle | JoinerPairingState::Failed(_) => Ok(()),
            JoinerPairingState::Active(_) => Err(DesktopStateError::PairingInProgress),
            JoinerPairingState::Recovery { .. } => Err(DesktopStateError::PairingRecovery),
        }
    }

    fn require_uninitialized_account(&self) -> Result<StartupAccount, DesktopStateError> {
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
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
            JoinerPairingState::Idle | JoinerPairingState::Failed(_) => Ok(()),
            JoinerPairingState::Active(_) => Err(DesktopStateError::PairingInProgress),
            JoinerPairingState::Recovery { .. } => Err(DesktopStateError::PairingRecovery),
        }
    }

    async fn reap_pairing_task(&self) -> Result<(), DesktopStateError> {
        let mut slot = self
            .joiner_pairing_task
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        match slot.take() {
            Some(JoinerPairingTaskSlot::Pending(mut receiver)) => match receiver.try_recv() {
                Ok(task) if task.is_finished() => Ok(()),
                Ok(task) => {
                    *slot = Some(JoinerPairingTaskSlot::Running(task));
                    Err(DesktopStateError::PairingInProgress)
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                    *slot = Some(JoinerPairingTaskSlot::Pending(receiver));
                    Err(DesktopStateError::PairingInProgress)
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => Ok(()),
            },
            Some(JoinerPairingTaskSlot::Running(task)) if !task.is_finished() => {
                *slot = Some(JoinerPairingTaskSlot::Running(task));
                Err(DesktopStateError::PairingInProgress)
            }
            Some(JoinerPairingTaskSlot::Running(_)) | None => Ok(()),
        }
    }
}

pub(crate) enum JoinerPairingAttemptError {
    Fresh(DevicePairingError),
    Recovery(PairingRecoveryError),
    TaskFailed,
}

impl JoinerPairingAttemptError {
    fn is_cancelled(&self) -> bool {
        matches!(
            self,
            Self::Fresh(DevicePairingError::Cancelled)
                | Self::Recovery(PairingRecoveryError::Cancelled)
        )
    }

    fn failure(&self) -> PairingFailureSnapshot {
        match self {
            Self::Fresh(DevicePairingError::Timeout) => PairingFailureSnapshot::TimedOut,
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
            _ => PairingFailureSnapshot::Failed,
        }
    }
}

fn serialize_pairing_code<S>(code: &Zeroizing<String>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_str(code.as_str())
}
