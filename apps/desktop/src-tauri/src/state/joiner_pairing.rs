use std::sync::{Arc, atomic::Ordering};

use hub_app::{
    DevicePairingError, DevicePairingProgress, DevicePairingReport, PairingRecoveryError,
    PendingDevicePairing, PendingPairingRecovery,
};
use hub_core::ids::PairingSessionId;
use hub_store::PairingBootstrapStage;
use tokio::{sync::oneshot, task::JoinHandle};
use zeroize::Zeroizing;

use super::{AppSnapshot, DesktopState, DesktopStateError, StartupAccount};

mod completion;
mod discard;
mod snapshot;
#[cfg(test)]
mod tests;
pub(super) use snapshot::{JoinerPairingSnapshot, PairingFailureSnapshot};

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

pub(super) enum JoinerPairingState {
    Idle,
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

pub(super) struct ActivePairing {
    attempt_id: u64,
    session_id: PairingSessionId,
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
        expected_session_id: &str,
    ) -> Result<JoinerPairingAction, DesktopStateError> {
        let expected = discard::parse_session_id(expected_session_id)?;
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
                JoinerPairingState::Recovery { session_id, .. } if session_id == expected => {}
                JoinerPairingState::Active(_) => {
                    return Err(DesktopStateError::PairingInProgress);
                }
                _ => return Err(DesktopStateError::PairingNotActive),
            }
        }
        self.reap_pairing_task().await?;
        let mode = self.network.lock().await.endpoint_mode();
        let pending =
            match PendingPairingRecovery::start(Arc::clone(&self.app), mode, expected).await {
                Ok(pending) => pending,
                Err(PairingRecoveryError::AlreadyReady) => return self.finish_ready_pairing(),
                Err(_) => return Err(DesktopStateError::PairingRecovery),
            };
        self.activate_pairing(
            account,
            JoinerPairingAttempt::Recovery(Box::new(pending)),
            None,
            0,
            ActivePairingStage::CatchingUp,
        )
        .map(JoinerPairingAction::Started)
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
        let session_id = attempt.session_id();
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let (task_tx, task_rx) = oneshot::channel();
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
            attempt_id,
            session_id,
            stage,
            pairing_code,
            expires_at_ms,
            cancel: Some(cancel_tx),
        });
        *task_slot = Some(JoinerPairingTaskSlot::Pending(task_rx));
        drop(task_slot);
        drop(pairing);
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
            JoinerPairingState::Idle | JoinerPairingState::Failed { .. } => Ok(()),
            JoinerPairingState::Active(_) => Err(DesktopStateError::PairingInProgress),
            JoinerPairingState::Recovery { .. } | JoinerPairingState::DiscardRequired { .. } => {
                Err(DesktopStateError::PairingRecovery)
            }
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
            JoinerPairingState::Idle | JoinerPairingState::Failed { .. } => Ok(()),
            JoinerPairingState::Active(_) => Err(DesktopStateError::PairingInProgress),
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
