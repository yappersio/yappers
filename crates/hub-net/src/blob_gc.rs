use std::{
    collections::HashSet,
    sync::{Arc, Mutex, PoisonError},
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
/// How long an armed collection waits for the GC loop to take it. The loop parks in the
/// protect callback while idle and takes an armed collection within about one
/// [`GC_RESTART_DELAY`]; one that does not is gone: iroh-blobs ends its GC loop for good on
/// the first error of a run (`store::gc::run_gc` breaks), and nothing restarts it.
const GC_PICKUP_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a run the loop took may hold the store's exclusive lock. A slow run must finish
/// under the lock; only a run that exceeds five minutes is treated as gone (D3/F11).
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
        started: oneshot::Sender<()>,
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
    /// A collection did not end (D3): the loop is gone or stuck. The store's exclusive lock is
    /// released at once -- every send, download, open and serve waits on it -- and every later
    /// collection fails fast until the store is loaded again. A late call of the callback parks.
    Poisoned,
    /// The store shut down ([`BlobGcController::close`]): the callback lets iroh-blobs' GC loop
    /// run once more, against the closed database, so the run fails at its first read, before
    /// any delete, and the loop ends. Only then does the loop let go of its store handle, and
    /// with the last handle the store's own runtime and its threads go.
    Closed,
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
        let (started, taken) = oneshot::channel();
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
                BlobGcState::Poisoned | BlobGcState::Closed => {
                    return Err(BlobGcControllerError::Poisoned);
                }
            }
            *state = BlobGcState::Armed {
                protected,
                started,
                completion,
                exclusive,
            };
        }
        self.armed.notify_one();

        if matches!(
            tokio::time::timeout(GC_PICKUP_TIMEOUT, taken).await,
            Ok(Ok(()))
        ) {
            let _ = tokio::time::timeout(GC_COMPLETION_TIMEOUT, completed).await;
        }
        self.take_completed_or_poison()
    }

    fn take_completed_or_poison(&self) -> Result<OwnedRwLockWriteGuard<()>, BlobGcControllerError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| BlobGcControllerError::Poisoned)?;
        match std::mem::replace(&mut *state, BlobGcState::Poisoned) {
            BlobGcState::Completed { exclusive } => {
                *state = BlobGcState::Idle;
                Ok(exclusive)
            }
            // Dropped here: the lock is never parked with the poisoned state.
            BlobGcState::Armed { .. } | BlobGcState::Running { .. } | BlobGcState::Idle => {
                tracing::warn!(
                    "blob store: a collection did not end; collections stop until the next start"
                );
                Err(BlobGcControllerError::Indeterminate)
            }
            BlobGcState::Poisoned | BlobGcState::Closed => Err(BlobGcControllerError::Poisoned),
        }
    }

    /// Ends iroh-blobs' GC loop once the store's database shut down. Call it only after a
    /// successful shutdown: a run against an open database with nothing protected would delete
    /// every blob.
    pub(crate) fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        *state = BlobGcState::Closed;
        drop(state);
        self.armed.notify_one();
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
            started,
            completion,
            exclusive,
        } => {
            live.extend(protected);
            started.send(()).ok();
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
        BlobGcState::Poisoned => {
            *state = BlobGcState::Poisoned;
            None
        }
        BlobGcState::Closed => {
            *state = BlobGcState::Closed;
            Some(ProtectOutcome::Continue)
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

    use super::{BlobGcController, BlobGcState};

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

    /// A closed store's parked callback answers at once, and every later call too, so
    /// iroh-blobs' GC loop runs against the closed database, fails and lets the store go; a
    /// collection on a closed store fails fast.
    #[tokio::test]
    async fn closing_wakes_the_parked_callback_so_the_gc_loop_ends() {
        let controller = BlobGcController::new();
        let callback = controller.config().add_protected.unwrap();
        let parked = tokio::spawn({
            let callback = Arc::clone(&callback);
            async move {
                let mut live = HashSet::new();
                (callback(&mut live).await, live)
            }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!parked.is_finished(), "an open store's GC parks");
        controller.close();
        let (outcome, live) = tokio::time::timeout(Duration::from_secs(5), parked)
            .await
            .expect("closing wakes the parked callback")
            .unwrap();
        assert!(matches!(outcome, ProtectOutcome::Continue));
        assert!(live.is_empty());
        let mut live = HashSet::new();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(5), callback(&mut live))
                .await
                .expect("a closed store's callback never parks again"),
            ProtectOutcome::Continue
        ));
        let lock = Arc::new(tokio::sync::RwLock::new(()));
        let exclusive = Arc::clone(&lock).write_owned().await;
        assert_eq!(
            controller.collect(HashSet::new(), exclusive).await.err(),
            Some(super::BlobGcControllerError::Poisoned)
        );
    }

    /// D3: iroh-blobs ends its GC loop on the first error of a run, so an armed collection may
    /// never be taken, or a taken run never end. Either way the collection gives the store's
    /// exclusive lock back at once -- sends, downloads, opens and serves go on -- and every
    /// later collection fails fast instead of waiting.
    #[tokio::test(start_paused = true)]
    async fn a_collection_the_gc_loop_never_ends_releases_the_lock() {
        use super::BlobGcControllerError;

        // Never taken: the loop is gone.
        let controller = BlobGcController::new();
        let lock = Arc::new(tokio::sync::RwLock::new(()));
        let exclusive = Arc::clone(&lock).write_owned().await;
        assert_eq!(
            controller.collect(HashSet::new(), exclusive).await.err(),
            Some(BlobGcControllerError::Indeterminate)
        );
        assert!(lock.try_read().is_ok(), "the exclusive lock is not parked");
        let exclusive = Arc::clone(&lock).write_owned().await;
        assert_eq!(
            controller.collect(HashSet::new(), exclusive).await.err(),
            Some(BlobGcControllerError::Poisoned)
        );
        assert!(lock.try_read().is_ok());

        // Taken, and the run never ends: its error ended the loop.
        let controller = BlobGcController::new();
        let callback = controller.config().add_protected.unwrap();
        let exclusive = Arc::clone(&lock).write_owned().await;
        let collecting = tokio::spawn({
            let controller = controller.clone();
            async move { controller.collect(HashSet::new(), exclusive).await.err() }
        });
        let mut live = HashSet::new();
        assert!(matches!(
            callback(&mut live).await,
            ProtectOutcome::Continue
        ));
        assert_eq!(
            collecting.await.unwrap(),
            Some(BlobGcControllerError::Indeterminate)
        );
        assert!(lock.try_read().is_ok(), "the exclusive lock is not parked");
        let mut live = HashSet::new();
        assert!(
            tokio::time::timeout(Duration::from_secs(1), callback(&mut live))
                .await
                .is_err(),
            "a late call of the callback parks"
        );
    }

    /// F11: a run the loop took keeps the exclusive lock past a minute; only the five-minute
    /// completion timeout treats it as gone.
    #[tokio::test(start_paused = true)]
    async fn a_taken_run_keeps_the_lock_past_a_minute() {
        let controller = BlobGcController::new();
        let callback = controller.config().add_protected.unwrap();
        let lock = Arc::new(tokio::sync::RwLock::new(()));
        let exclusive = Arc::clone(&lock).write_owned().await;
        let collecting = tokio::spawn({
            let controller = controller.clone();
            async move {
                controller
                    .collect(HashSet::new(), exclusive)
                    .await
                    .map(|_| ())
            }
        });
        let mut live = HashSet::new();
        assert!(matches!(
            callback(&mut live).await,
            ProtectOutcome::Continue
        ));
        tokio::time::advance(Duration::from_secs(61)).await;
        tokio::task::yield_now().await;
        assert!(
            lock.try_read().is_err(),
            "a slow run the loop took keeps the lock"
        );

        {
            let mut state = controller.state.lock().unwrap();
            let previous = std::mem::replace(&mut *state, BlobGcState::Poisoned);
            match previous {
                BlobGcState::Running {
                    completion,
                    exclusive,
                } => {
                    let _ = completion.send(());
                    *state = BlobGcState::Completed { exclusive };
                }
                other => {
                    *state = other;
                    panic!("the collection must be running");
                }
            }
        }
        assert_eq!(collecting.await.unwrap().err(), None);
        assert!(lock.try_read().is_ok(), "the lock returns with the result");
    }
}
