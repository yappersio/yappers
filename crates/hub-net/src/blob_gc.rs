use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use iroh_blobs::{
    Hash,
    store::{GcConfig, ProtectCb, ProtectOutcome},
};
use tokio::sync::{OwnedRwLockWriteGuard, oneshot};

/// How often iroh-blobs' GC loop asks whether a collection is armed. Every idle pass wakes the
/// store's runtime, so a shorter poll costs a phone's sleep; an armed collection waits about two
/// polls while it holds the store's exclusive lock (test round 2026-10-15 #3).
const GC_POLL_INTERVAL: Duration = Duration::from_secs(1);
const GC_COMPLETION_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug)]
pub(crate) struct BlobGcController {
    state: Arc<Mutex<BlobGcState>>,
}

#[derive(Debug)]
enum BlobGcState {
    Idle,
    Armed {
        protected: HashSet<Hash>,
        completion: oneshot::Sender<()>,
        exclusive: OwnedRwLockWriteGuard<()>,
    },
    Running {
        completion: oneshot::Sender<()>,
        exclusive: OwnedRwLockWriteGuard<()>,
    },
    Completed {
        exclusive: OwnedRwLockWriteGuard<()>,
    },
    Poisoned {
        _exclusive: Option<OwnedRwLockWriteGuard<()>>,
    },
}

impl BlobGcController {
    pub(crate) fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(BlobGcState::Idle)),
        }
    }

    pub(crate) fn config(&self) -> GcConfig {
        let state = Arc::clone(&self.state);
        let callback: ProtectCb = Arc::new(move |live: &mut HashSet<Hash>| {
            let outcome = match state.lock() {
                Ok(mut state) => match std::mem::replace(&mut *state, BlobGcState::Idle) {
                    BlobGcState::Armed {
                        protected,
                        completion,
                        exclusive,
                    } => {
                        live.extend(protected);
                        *state = BlobGcState::Running {
                            completion,
                            exclusive,
                        };
                        ProtectOutcome::Continue
                    }
                    BlobGcState::Running {
                        completion,
                        exclusive,
                    } => {
                        *state = BlobGcState::Completed { exclusive };
                        completion.send(()).ok();
                        ProtectOutcome::Abort
                    }
                    BlobGcState::Completed { exclusive } => {
                        *state = BlobGcState::Completed { exclusive };
                        ProtectOutcome::Abort
                    }
                    BlobGcState::Idle => ProtectOutcome::Abort,
                    BlobGcState::Poisoned { _exclusive } => {
                        *state = BlobGcState::Poisoned { _exclusive };
                        ProtectOutcome::Abort
                    }
                },
                Err(_) => ProtectOutcome::Abort,
            };
            Box::pin(std::future::ready(outcome))
        });
        GcConfig {
            interval: GC_POLL_INTERVAL,
            add_protected: Some(callback),
        }
    }

    pub(crate) async fn collect(
        &self,
        protected: HashSet<Hash>,
        exclusive: OwnedRwLockWriteGuard<()>,
    ) -> Result<OwnedRwLockWriteGuard<()>, BlobGcControllerError> {
        let (completion, completed) = oneshot::channel();
        {
            let mut state = self
                .state
                .lock()
                .map_err(|_| BlobGcControllerError::Poisoned)?;
            match &*state {
                BlobGcState::Idle => {}
                BlobGcState::Armed { .. }
                | BlobGcState::Running { .. }
                | BlobGcState::Completed { .. } => {
                    return Err(BlobGcControllerError::Busy);
                }
                BlobGcState::Poisoned { .. } => return Err(BlobGcControllerError::Poisoned),
            }
            *state = BlobGcState::Armed {
                protected,
                completion,
                exclusive,
            };
        }

        let _ = tokio::time::timeout(GC_COMPLETION_TIMEOUT, completed).await;
        self.take_completed_or_poison()
    }

    fn take_completed_or_poison(&self) -> Result<OwnedRwLockWriteGuard<()>, BlobGcControllerError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| BlobGcControllerError::Poisoned)?;
        match std::mem::replace(&mut *state, BlobGcState::Idle) {
            BlobGcState::Completed { exclusive } => Ok(exclusive),
            BlobGcState::Armed { exclusive, .. } | BlobGcState::Running { exclusive, .. } => {
                *state = BlobGcState::Poisoned {
                    _exclusive: Some(exclusive),
                };
                Err(BlobGcControllerError::Indeterminate)
            }
            BlobGcState::Poisoned { _exclusive } => {
                *state = BlobGcState::Poisoned { _exclusive };
                Err(BlobGcControllerError::Poisoned)
            }
            BlobGcState::Idle => {
                *state = BlobGcState::Poisoned { _exclusive: None };
                Err(BlobGcControllerError::Indeterminate)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn is_active(&self) -> bool {
        self.state.lock().is_ok_and(|state| {
            matches!(
                *state,
                BlobGcState::Armed { .. }
                    | BlobGcState::Running { .. }
                    | BlobGcState::Completed { .. }
            )
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlobGcControllerError {
    Busy,
    Poisoned,
    Indeterminate,
}
