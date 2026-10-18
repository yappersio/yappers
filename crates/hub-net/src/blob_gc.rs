use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use iroh_blobs::{
    Hash,
    store::{GcConfig, ProtectCb, ProtectOutcome},
};
use tokio::sync::{Notify, OwnedRwLockWriteGuard, oneshot};

/// iroh-blobs' GC loop sleeps this long before each call of its protect callback. The callback
/// parks until a collection is armed (net-room-mailbox #10), so an idle store's GC never wakes
/// its runtime and this delay only sets how soon an armed collection starts and its end is seen:
/// about two delays while it holds the store's exclusive lock.
const GC_RESTART_DELAY: Duration = Duration::from_millis(50);
const GC_COMPLETION_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug)]
pub(crate) struct BlobGcController {
    state: Arc<Mutex<BlobGcState>>,
    /// Woken when a collection is armed, for the parked protect callback.
    armed: Arc<Notify>,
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
            armed: Arc::new(Notify::new()),
        }
    }

    pub(crate) fn config(&self) -> GcConfig {
        let state = Arc::clone(&self.state);
        let armed = Arc::clone(&self.armed);
        let callback: ProtectCb = Arc::new(move |live: &mut HashSet<Hash>| {
            let state = Arc::clone(&state);
            let armed = Arc::clone(&armed);
            Box::pin(async move {
                loop {
                    // Enabled before the state is read, so an arm in between
                    // is never missed.
                    let notified = armed.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if let Some(outcome) = protect_step(&state, live) {
                        return outcome;
                    }
                    notified.await;
                }
            })
        });
        GcConfig {
            interval: GC_RESTART_DELAY,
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
        self.armed.notify_one();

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

/// What the protect callback answers in `state`, moving it on; `None` while
/// no collection is armed or running, for the callback to park on.
fn protect_step(state: &Mutex<BlobGcState>, live: &mut HashSet<Hash>) -> Option<ProtectOutcome> {
    // A poisoned lock never collects again: it parks for good.
    let mut state = state.lock().ok()?;
    match std::mem::replace(&mut *state, BlobGcState::Idle) {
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
            Some(ProtectOutcome::Continue)
        }
        BlobGcState::Running {
            completion,
            exclusive,
        } => {
            *state = BlobGcState::Completed { exclusive };
            completion.send(()).ok();
            Some(ProtectOutcome::Abort)
        }
        BlobGcState::Completed { exclusive } => {
            *state = BlobGcState::Completed { exclusive };
            None
        }
        BlobGcState::Idle => None,
        BlobGcState::Poisoned { _exclusive } => {
            *state = BlobGcState::Poisoned { _exclusive };
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlobGcControllerError {
    Busy,
    Poisoned,
    Indeterminate,
}

#[cfg(test)]
mod tests {
    use std::{collections::HashSet, sync::Arc, time::Duration};

    use iroh_blobs::{Hash, store::ProtectOutcome};

    use super::BlobGcController;

    /// net-room-mailbox #10: an idle store's protect callback parks instead of
    /// answering, so iroh-blobs' GC loop never wakes; an armed collection
    /// wakes it at once, and the next call ends the collection.
    #[tokio::test]
    async fn the_protect_callback_parks_until_a_collection_is_armed() {
        let controller = BlobGcController::new();
        let callback = controller.config().add_protected.unwrap();
        let mut live = HashSet::new();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), callback(&mut live))
                .await
                .is_err(),
            "an idle store's GC waits without answering"
        );

        let lock = Arc::new(tokio::sync::RwLock::new(()));
        let exclusive = Arc::clone(&lock).write_owned().await;
        let kept = Hash::new(b"kept");
        let collecting = tokio::spawn({
            let controller = controller.clone();
            async move { controller.collect(HashSet::from([kept]), exclusive).await }
        });
        let mut live = HashSet::new();
        let armed = tokio::time::timeout(Duration::from_secs(5), callback(&mut live))
            .await
            .expect("an armed collection wakes the parked callback");
        assert!(matches!(armed, ProtectOutcome::Continue));
        assert!(live.contains(&kept));
        let mut live = HashSet::new();
        let ended = tokio::time::timeout(Duration::from_secs(5), callback(&mut live))
            .await
            .expect("the call after the run ends the collection");
        assert!(matches!(ended, ProtectOutcome::Abort));
        let exclusive = collecting.await.unwrap().unwrap();
        drop(exclusive);
        assert!(!controller.is_active());
    }
}
