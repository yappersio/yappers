//! Per-relationship delivery cancellation fences.
//!
//! Callers acquire a permit immediately before generic relationship I/O. A
//! block path begins a close intent before publishing its durable decision.
//! The intent invalidates existing permits and prevents new ones until dropped.

use std::{
    collections::BTreeMap,
    future::Future,
    sync::{Arc, Mutex, Weak},
};

use hub_core::ids::AccountId;

/// Exact local-account and peer-account scope for one delivery fence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RelationshipDeliveryKey {
    local_account: AccountId,
    peer_account: AccountId,
}

impl RelationshipDeliveryKey {
    #[must_use]
    pub const fn new(local_account: AccountId, peer_account: AccountId) -> Self {
        Self {
            local_account,
            peer_account,
        }
    }

    #[must_use]
    pub const fn local_account(self) -> AccountId {
        self.local_account
    }

    #[must_use]
    pub const fn peer_account(self) -> AccountId {
        self.peer_account
    }
}

/// Relationship delivery stopped by a close intent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationshipDeliveryClosed {
    /// Close won before attempt start; supplied future was never polled.
    ClosedBeforeStart,
    /// Attempt started first, then close cancelled local waiting.
    ///
    /// Transport side effect and remote observation are unknown. Receiver-side
    /// authority validation remains final defense.
    StartedThenCancelled,
}

impl std::fmt::Display for RelationshipDeliveryClosed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ClosedBeforeStart => {
                formatter.write_str("relationship delivery closed before attempt start")
            }
            Self::StartedThenCancelled => formatter.write_str(
                "relationship delivery started before close; transport outcome is unknown",
            ),
        }
    }
}

impl std::error::Error for RelationshipDeliveryClosed {}

/// Weak, peer-scoped registry for relationship delivery fences.
#[derive(Clone, Default)]
pub struct RelationshipDeliveryCoordinator {
    entries: Arc<Mutex<BTreeMap<RelationshipDeliveryKey, Weak<RelationshipDeliveryState>>>>,
}

impl RelationshipDeliveryCoordinator {
    /// Acquires a permit for one imminent relationship I/O operation.
    ///
    /// This method does not inspect durable contact state. Callers must make
    /// that check after acquiring a fresh permit and before starting I/O.
    pub fn acquire(
        &self,
        key: RelationshipDeliveryKey,
    ) -> Result<RelationshipDeliveryPermit, RelationshipDeliveryClosed> {
        let state = self.state_for(key);
        let generation = state.acquire_generation()?;
        Ok(RelationshipDeliveryPermit { state, generation })
    }

    /// Starts a close intent before its caller publishes a durable block.
    ///
    /// Dropping an unsuccessful intent reopens new permits. Existing permits
    /// remain cancelled because this increments the generation exactly once.
    #[must_use]
    pub fn begin_close(&self, key: RelationshipDeliveryKey) -> RelationshipCloseIntent {
        let state = self.state_for(key);
        let counted = state.begin_close();
        RelationshipCloseIntent { state, counted }
    }

    /// Removes registry entries whose permits and close intents have all dropped.
    pub fn prune(&self) -> usize {
        let mut entries = self
            .entries
            .lock()
            .expect("relationship delivery registry poisoned");
        let before = entries.len();
        entries.retain(|_, state| state.strong_count() != 0);
        before - entries.len()
    }

    fn state_for(&self, key: RelationshipDeliveryKey) -> Arc<RelationshipDeliveryState> {
        let mut entries = self
            .entries
            .lock()
            .expect("relationship delivery registry poisoned");
        entries.retain(|_, state| state.strong_count() != 0);
        if let Some(state) = entries.get(&key).and_then(Weak::upgrade) {
            return state;
        }

        let state = Arc::new(RelationshipDeliveryState::default());
        entries.insert(key, Arc::downgrade(&state));
        state
    }
}

struct RelationshipDeliveryState {
    fence: Mutex<RelationshipFenceState>,
    changed: tokio::sync::Notify,
}

impl Default for RelationshipDeliveryState {
    fn default() -> Self {
        Self {
            fence: Mutex::new(RelationshipFenceState::default()),
            changed: tokio::sync::Notify::new(),
        }
    }
}

#[derive(Default)]
struct RelationshipFenceState {
    generation: u64,
    active_closes: usize,
    overflowed: bool,
}

impl RelationshipDeliveryState {
    fn acquire_generation(&self) -> Result<u64, RelationshipDeliveryClosed> {
        let fence = self
            .fence
            .lock()
            .expect("relationship delivery fence poisoned");
        if fence.overflowed || fence.active_closes != 0 {
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        } else {
            Ok(fence.generation)
        }
    }

    fn try_start(&self, generation: u64) -> Result<(), RelationshipDeliveryClosed> {
        let fence = self
            .fence
            .lock()
            .expect("relationship delivery fence poisoned");
        if fence.overflowed || fence.active_closes != 0 || fence.generation != generation {
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        } else {
            Ok(())
        }
    }

    fn finish(&self, generation: u64) -> Result<(), RelationshipDeliveryClosed> {
        let fence = self
            .fence
            .lock()
            .expect("relationship delivery fence poisoned");
        if fence.overflowed || fence.active_closes != 0 || fence.generation != generation {
            Err(RelationshipDeliveryClosed::StartedThenCancelled)
        } else {
            Ok(())
        }
    }

    fn is_cancelled(&self, generation: u64) -> bool {
        let fence = self
            .fence
            .lock()
            .expect("relationship delivery fence poisoned");
        fence.overflowed || fence.active_closes != 0 || fence.generation != generation
    }

    fn begin_close(&self) -> bool {
        let counted = {
            let mut fence = self
                .fence
                .lock()
                .expect("relationship delivery fence poisoned");
            match (
                fence.active_closes.checked_add(1),
                fence.generation.checked_add(1),
            ) {
                (Some(active_closes), Some(generation)) if !fence.overflowed => {
                    fence.active_closes = active_closes;
                    fence.generation = generation;
                    true
                }
                _ => {
                    fence.overflowed = true;
                    false
                }
            }
        };
        self.changed.notify_waiters();
        counted
    }

    fn end_close(&self, counted: bool) {
        if counted {
            let mut fence = self
                .fence
                .lock()
                .expect("relationship delivery fence poisoned");
            if !fence.overflowed {
                match fence.active_closes.checked_sub(1) {
                    Some(active_closes) => fence.active_closes = active_closes,
                    None => fence.overflowed = true,
                }
            }
        }
        self.changed.notify_waiters();
    }
}

/// Permission for one relationship I/O attempt.
pub struct RelationshipDeliveryPermit {
    state: Arc<RelationshipDeliveryState>,
    generation: u64,
}

impl RelationshipDeliveryPermit {
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.state.is_cancelled(self.generation)
    }

    /// Resolves when a close intent cancels this permit.
    pub async fn cancelled(&self) {
        loop {
            let notified = self.state.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }

    /// Atomically starts one I/O attempt or rejects it before first poll.
    ///
    /// Start and close linearize under a small state mutex. When start wins,
    /// that mutex is released before the future is polled. A later cancellation
    /// reports [`RelationshipDeliveryClosed::StartedThenCancelled`]; it does not
    /// prove transport had no side effect.
    pub async fn run<Output, Work>(self, work: Work) -> Result<Output, RelationshipDeliveryClosed>
    where
        Work: Future<Output = Output>,
    {
        self.state.try_start(self.generation)?;
        let state = Arc::clone(&self.state);
        let generation = self.generation;

        tokio::select! {
            biased;
            () = self.cancelled() => Err(RelationshipDeliveryClosed::StartedThenCancelled),
            output = work => {
                state.finish(generation)?;
                Ok(output)
            },
        }
    }
}

/// Active close intent. Begin before durable block publication.
pub struct RelationshipCloseIntent {
    state: Arc<RelationshipDeliveryState>,
    counted: bool,
}

impl Drop for RelationshipCloseIntent {
    fn drop(&mut self) {
        self.state.end_close(self.counted);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        future,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    use super::{
        RelationshipDeliveryClosed, RelationshipDeliveryCoordinator, RelationshipDeliveryKey,
    };
    use hub_core::ids::AccountId;

    fn key(local: u8, peer: u8) -> RelationshipDeliveryKey {
        RelationshipDeliveryKey::new(
            AccountId::from_bytes([local; AccountId::BYTE_LEN]),
            AccountId::from_bytes([peer; AccountId::BYTE_LEN]),
        )
    }

    #[tokio::test]
    async fn pre_poll_close_never_polls_work() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let permit = coordinator.acquire(key(1, 2)).expect("permit");
        let intent = coordinator.begin_close(key(1, 2));
        let polled = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&polled);

        let result = permit
            .run(future::poll_fn(move |_| {
                observed.store(true, Ordering::Release);
                std::task::Poll::<()>::Ready(())
            }))
            .await;

        assert_eq!(result, Err(RelationshipDeliveryClosed::ClosedBeforeStart));
        assert!(!polled.load(Ordering::Acquire));
        drop(intent);
    }

    #[tokio::test]
    async fn close_cancels_in_flight_work() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let permit = coordinator.acquire(key(1, 2)).expect("permit");
        let (started, started_waiter) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            permit
                .run(async move {
                    let _ = started.send(());
                    future::pending::<()>().await;
                })
                .await
        });

        started_waiter.await.expect("work starts");
        let intent = coordinator.begin_close(key(1, 2));
        assert_eq!(
            task.await.expect("task joins"),
            Err(RelationshipDeliveryClosed::StartedThenCancelled)
        );
        drop(intent);
    }

    #[tokio::test]
    async fn close_during_ready_poll_marks_started_then_cancelled() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let peer = key(1, 2);
        let permit = coordinator.acquire(peer).expect("permit");
        let close_coordinator = coordinator.clone();

        let result = permit
            .run(future::poll_fn(move |_| {
                let intent = close_coordinator.begin_close(peer);
                drop(intent);
                std::task::Poll::Ready(7_u8)
            }))
            .await;

        assert_eq!(
            result,
            Err(RelationshipDeliveryClosed::StartedThenCancelled)
        );
    }

    #[tokio::test]
    async fn dropped_close_reopens_new_permits_but_not_old_one() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let old = coordinator.acquire(key(1, 2)).expect("old permit");
        let intent = coordinator.begin_close(key(1, 2));
        assert!(matches!(
            coordinator.acquire(key(1, 2)),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));

        drop(intent);
        let fresh = coordinator.acquire(key(1, 2)).expect("fresh permit");
        assert!(old.is_cancelled());
        assert!(!fresh.is_cancelled());
        assert_eq!(
            old.run(async {}).await,
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        );
        assert_eq!(fresh.run(async { 7_u8 }).await, Ok(7));
    }

    #[tokio::test]
    async fn close_isolated_to_exact_peer() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let peer_a = key(1, 2);
        let peer_b = key(1, 3);
        let permit_a = coordinator.acquire(peer_a).expect("peer a permit");
        let permit_b = coordinator.acquire(peer_b).expect("peer b permit");
        let intent = coordinator.begin_close(peer_a);

        assert!(permit_a.is_cancelled());
        assert!(!permit_b.is_cancelled());
        assert_eq!(
            coordinator
                .acquire(peer_b)
                .expect("peer b new permit")
                .run(async { 9 })
                .await,
            Ok(9)
        );
        drop(intent);
    }

    #[test]
    fn registry_prunes_dropped_peer_state() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let permit = coordinator.acquire(key(1, 2)).expect("permit");
        assert_eq!(coordinator.prune(), 0);
        drop(permit);
        assert_eq!(coordinator.prune(), 1);
    }

    #[test]
    fn generation_overflow_fails_closed_permanently() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let peer = key(1, 2);
        let state = coordinator.state_for(peer);
        state.fence.lock().expect("fence").generation = u64::MAX;

        let intent = coordinator.begin_close(peer);
        assert!(matches!(
            coordinator.acquire(peer),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));
        drop(intent);
        assert!(matches!(
            coordinator.acquire(peer),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));
    }
}
