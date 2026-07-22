//! Per-relationship delivery cancellation fences.
//!
//! Callers acquire a permit immediately before generic relationship I/O. A
//! block path begins a close intent before publishing its durable decision.
//! The intent invalidates existing permits and prevents new ones until dropped.

use std::{
    collections::{BTreeMap, BTreeSet},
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

/// Weak account- and peer-scoped registry for relationship delivery fences.
#[derive(Clone, Default)]
pub struct RelationshipDeliveryCoordinator {
    registry: Arc<Mutex<RelationshipDeliveryRegistry>>,
}

#[derive(Default)]
struct RelationshipDeliveryRegistry {
    peers: BTreeMap<RelationshipDeliveryKey, Weak<RelationshipDeliveryState>>,
    locals: BTreeMap<AccountId, Weak<RelationshipCloseState>>,
    overflowed_peers: BTreeSet<RelationshipDeliveryKey>,
    overflowed_locals: BTreeSet<AccountId>,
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
        let (local_generation, peer_generation) = state.acquire_generations()?;
        Ok(RelationshipDeliveryPermit {
            state,
            local_generation,
            peer_generation,
        })
    }

    /// Starts a close intent before its caller publishes a durable block.
    ///
    /// Dropping an unsuccessful intent reopens new permits. Existing permits
    /// remain cancelled because this increments the generation exactly once.
    #[must_use]
    pub fn begin_close(&self, key: RelationshipDeliveryKey) -> RelationshipCloseIntent {
        let state = self.state_for(key);
        RelationshipCloseIntent::begin_peer(state)
    }

    /// Starts close intents for every currently live peer under one local account.
    ///
    /// Parent and peer state references are snapshotted under the registry lock.
    /// Close transitions happen after unlock. A permit that starts between those
    /// steps is a pre-close in-flight attempt and is cancelled by the parent.
    #[must_use]
    pub fn begin_close_for_local(
        &self,
        local_account: AccountId,
    ) -> RelationshipAccountCloseIntent {
        let (parent, peers) = self.snapshot_for_local(local_account);
        Self::begin_close_for_snapshot(parent, peers)
    }

    fn begin_close_for_snapshot(
        parent: Arc<RelationshipCloseState>,
        peers: Vec<Arc<RelationshipDeliveryState>>,
    ) -> RelationshipAccountCloseIntent {
        let parent_intent = RelationshipCloseIntent::begin_local(parent);
        let peer_intents = peers
            .into_iter()
            .map(RelationshipCloseIntent::begin_peer)
            .collect();
        RelationshipAccountCloseIntent {
            peer_intents,
            parent_intent: Some(parent_intent),
        }
    }

    /// Removes dead weak peer states. Overflow tombstones remain fail-closed.
    pub fn prune(&self) -> usize {
        let mut registry = self
            .registry
            .lock()
            .expect("relationship delivery registry poisoned");
        let before = registry.peers.len();
        Self::prune_registry(&mut registry);
        before - registry.peers.len()
    }

    fn state_for(&self, key: RelationshipDeliveryKey) -> Arc<RelationshipDeliveryState> {
        let mut registry = self
            .registry
            .lock()
            .expect("relationship delivery registry poisoned");
        Self::prune_registry(&mut registry);
        if let Some(state) = registry.peers.get(&key).and_then(Weak::upgrade) {
            return state;
        }

        let local = self.local_state_for(&mut registry, key.local_account);
        let peer_overflowed = registry.overflowed_peers.contains(&key);
        let state = Arc::new(RelationshipDeliveryState {
            local,
            peer: Arc::new(RelationshipCloseState::new(
                Arc::downgrade(&self.registry),
                RelationshipCloseScope::Peer(key),
                peer_overflowed,
            )),
        });
        registry.peers.insert(key, Arc::downgrade(&state));
        state
    }

    fn local_state_for(
        &self,
        registry: &mut RelationshipDeliveryRegistry,
        local_account: AccountId,
    ) -> Arc<RelationshipCloseState> {
        if let Some(state) = registry.locals.get(&local_account).and_then(Weak::upgrade) {
            return state;
        }

        let overflowed = registry.overflowed_locals.contains(&local_account);
        let state = Arc::new(RelationshipCloseState::new(
            Arc::downgrade(&self.registry),
            RelationshipCloseScope::Local(local_account),
            overflowed,
        ));
        registry
            .locals
            .insert(local_account, Arc::downgrade(&state));
        state
    }

    fn snapshot_for_local(
        &self,
        local_account: AccountId,
    ) -> (
        Arc<RelationshipCloseState>,
        Vec<Arc<RelationshipDeliveryState>>,
    ) {
        let mut registry = self
            .registry
            .lock()
            .expect("relationship delivery registry poisoned");
        Self::prune_registry(&mut registry);
        let parent = self.local_state_for(&mut registry, local_account);
        let peers = registry
            .peers
            .iter()
            .filter_map(|(key, state)| {
                (key.local_account == local_account)
                    .then(|| state.upgrade())
                    .flatten()
            })
            .collect();
        (parent, peers)
    }

    fn prune_registry(registry: &mut RelationshipDeliveryRegistry) {
        registry.peers.retain(|_, state| state.strong_count() != 0);
        registry.locals.retain(|_, state| state.strong_count() != 0);
    }
}

struct RelationshipDeliveryState {
    local: Arc<RelationshipCloseState>,
    peer: Arc<RelationshipCloseState>,
}

struct RelationshipCloseState {
    fence: Mutex<RelationshipFenceState>,
    changed: tokio::sync::Notify,
    registry: Weak<Mutex<RelationshipDeliveryRegistry>>,
    scope: RelationshipCloseScope,
}

#[derive(Clone, Copy)]
enum RelationshipCloseScope {
    Local(AccountId),
    Peer(RelationshipDeliveryKey),
}

impl RelationshipCloseState {
    fn new(
        registry: Weak<Mutex<RelationshipDeliveryRegistry>>,
        scope: RelationshipCloseScope,
        overflowed: bool,
    ) -> Self {
        Self {
            fence: Mutex::new(RelationshipFenceState {
                overflowed,
                ..RelationshipFenceState::default()
            }),
            changed: tokio::sync::Notify::new(),
            registry,
            scope,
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
    fn acquire_generations(&self) -> Result<(u64, u64), RelationshipDeliveryClosed> {
        let local = self
            .local
            .fence
            .lock()
            .expect("relationship delivery fence poisoned");
        let peer = self
            .peer
            .fence
            .lock()
            .expect("relationship delivery fence poisoned");
        if local.overflowed
            || local.active_closes != 0
            || peer.overflowed
            || peer.active_closes != 0
        {
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        } else {
            Ok((local.generation, peer.generation))
        }
    }

    fn try_start(
        &self,
        local_generation: u64,
        peer_generation: u64,
    ) -> Result<(), RelationshipDeliveryClosed> {
        if self.generations_are_open(local_generation, peer_generation) {
            Ok(())
        } else {
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        }
    }

    fn finish(
        &self,
        local_generation: u64,
        peer_generation: u64,
    ) -> Result<(), RelationshipDeliveryClosed> {
        if self.generations_are_open(local_generation, peer_generation) {
            Ok(())
        } else {
            Err(RelationshipDeliveryClosed::StartedThenCancelled)
        }
    }

    fn is_cancelled(&self, local_generation: u64, peer_generation: u64) -> bool {
        !self.generations_are_open(local_generation, peer_generation)
    }

    fn generations_are_open(&self, local_generation: u64, peer_generation: u64) -> bool {
        let local = self
            .local
            .fence
            .lock()
            .expect("relationship delivery fence poisoned");
        let peer = self
            .peer
            .fence
            .lock()
            .expect("relationship delivery fence poisoned");
        !local.overflowed
            && local.active_closes == 0
            && local.generation == local_generation
            && !peer.overflowed
            && peer.active_closes == 0
            && peer.generation == peer_generation
    }
}

impl RelationshipCloseState {
    fn begin_close(&self) -> bool {
        let (counted, overflowed) = {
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
                    (true, false)
                }
                _ => {
                    fence.overflowed = true;
                    (false, true)
                }
            }
        };
        if overflowed {
            self.retain_overflow_tombstone();
        }
        self.changed.notify_waiters();
        counted
    }

    fn end_close(&self, counted: bool) {
        let mut overflowed = false;
        if counted {
            let mut fence = self
                .fence
                .lock()
                .expect("relationship delivery fence poisoned");
            if !fence.overflowed {
                match fence.active_closes.checked_sub(1) {
                    Some(active_closes) => fence.active_closes = active_closes,
                    None => {
                        fence.overflowed = true;
                        overflowed = true;
                    }
                }
            }
        }
        if overflowed {
            self.retain_overflow_tombstone();
        }
        self.changed.notify_waiters();
    }

    fn retain_overflow_tombstone(&self) {
        let Some(registry) = self.registry.upgrade() else {
            return;
        };
        let mut registry = registry
            .lock()
            .expect("relationship delivery registry poisoned");
        match self.scope {
            RelationshipCloseScope::Local(account_id) => {
                registry.overflowed_locals.insert(account_id);
            }
            RelationshipCloseScope::Peer(key) => {
                registry.overflowed_peers.insert(key);
            }
        }
    }
}

/// Permission for one relationship I/O attempt.
pub struct RelationshipDeliveryPermit {
    state: Arc<RelationshipDeliveryState>,
    local_generation: u64,
    peer_generation: u64,
}

impl RelationshipDeliveryPermit {
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.state
            .is_cancelled(self.local_generation, self.peer_generation)
    }

    /// Resolves when a close intent cancels this permit.
    pub async fn cancelled(&self) {
        loop {
            let local_notified = self.state.local.changed.notified();
            let peer_notified = self.state.peer.changed.notified();
            tokio::pin!(local_notified);
            tokio::pin!(peer_notified);
            local_notified.as_mut().enable();
            peer_notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            tokio::select! {
                () = &mut local_notified => {}
                () = &mut peer_notified => {}
            }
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
        self.state
            .try_start(self.local_generation, self.peer_generation)?;
        let state = Arc::clone(&self.state);
        let local_generation = self.local_generation;
        let peer_generation = self.peer_generation;

        tokio::select! {
            biased;
            () = self.cancelled() => Err(RelationshipDeliveryClosed::StartedThenCancelled),
            output = work => {
                state.finish(local_generation, peer_generation)?;
                Ok(output)
            },
        }
    }
}

/// Active close intent. Begin before durable block publication.
pub struct RelationshipCloseIntent {
    state: Arc<RelationshipCloseState>,
    _peer_owner: Option<Arc<RelationshipDeliveryState>>,
    counted: bool,
}

impl RelationshipCloseIntent {
    fn begin_peer(peer_owner: Arc<RelationshipDeliveryState>) -> Self {
        let state = Arc::clone(&peer_owner.peer);
        let counted = state.begin_close();
        Self {
            state,
            _peer_owner: Some(peer_owner),
            counted,
        }
    }

    fn begin_local(state: Arc<RelationshipCloseState>) -> Self {
        let counted = state.begin_close();
        Self {
            state,
            _peer_owner: None,
            counted,
        }
    }
}

impl Drop for RelationshipCloseIntent {
    fn drop(&mut self) {
        self.state.end_close(self.counted);
    }
}

/// Account-wide close intent covering existing and newly created peer states.
pub struct RelationshipAccountCloseIntent {
    peer_intents: Vec<RelationshipCloseIntent>,
    parent_intent: Option<RelationshipCloseIntent>,
}

impl RelationshipAccountCloseIntent {
    #[must_use]
    pub fn peer_count(&self) -> usize {
        self.peer_intents.len()
    }
}

impl Drop for RelationshipAccountCloseIntent {
    fn drop(&mut self) {
        self.peer_intents.clear();
        self.parent_intent.take();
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

    #[test]
    fn peer_close_without_permit_survives_prune_until_intent_drop() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let peer = key(1, 2);
        let unrelated = coordinator.acquire(key(9, 9)).expect("unrelated permit");
        let intent = coordinator.begin_close(peer);
        drop(unrelated);
        coordinator.prune();

        assert!(matches!(
            coordinator.acquire(peer),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));
        drop(intent);

        let old_generation = coordinator.acquire(peer).expect("reopened permit");
        let second_intent = coordinator.begin_close(peer);
        drop(second_intent);
        let fresh = coordinator.acquire(peer).expect("fresh permit");
        assert!(old_generation.is_cancelled());
        assert!(!fresh.is_cancelled());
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
    fn close_for_local_filters_account_and_covers_live_peers() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let local_peer_a = coordinator.acquire(key(1, 2)).expect("local peer a");
        let local_peer_b = coordinator.acquire(key(1, 3)).expect("local peer b");
        let other_local = coordinator.acquire(key(4, 2)).expect("other local");

        let intent = coordinator.begin_close_for_local(AccountId::from_bytes([1; 32]));

        assert_eq!(intent.peer_count(), 2);
        assert!(local_peer_a.is_cancelled());
        assert!(local_peer_b.is_cancelled());
        assert!(!other_local.is_cancelled());
        drop(intent);
    }

    #[test]
    fn local_peer_sets_remain_isolated_for_same_peer() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let first_local = coordinator.acquire(key(1, 9)).expect("first local");
        let second_local = coordinator.acquire(key(2, 9)).expect("second local");

        let intent = coordinator.begin_close_for_local(AccountId::from_bytes([1; 32]));

        assert!(first_local.is_cancelled());
        assert!(!second_local.is_cancelled());
        assert!(coordinator.acquire(key(2, 9)).is_ok());
        drop(intent);
    }

    #[tokio::test]
    async fn peer_created_after_snapshot_starts_pre_close_then_is_cancelled() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let new_peer = key(1, 2);
        let (parent, peers) = coordinator.snapshot_for_local(AccountId::from_bytes([1; 32]));
        assert!(peers.is_empty());
        let pre_close = coordinator.acquire(new_peer).expect("pre-close permit");
        let (started, started_waiter) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            pre_close
                .run(async move {
                    let _ = started.send(());
                    future::pending::<()>().await;
                })
                .await
        });
        started_waiter.await.expect("attempt starts before close");

        let intent = RelationshipDeliveryCoordinator::begin_close_for_snapshot(parent, peers);
        assert_eq!(intent.peer_count(), 0);
        assert_eq!(
            task.await.expect("task joins"),
            Err(RelationshipDeliveryClosed::StartedThenCancelled)
        );
        assert!(matches!(
            coordinator.acquire(key(1, 3)),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));
        drop(intent);
        assert!(coordinator.acquire(key(1, 3)).is_ok());
    }

    #[test]
    fn account_close_without_peers_blocks_new_states_until_intent_drop() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let local_account = AccountId::from_bytes([1; 32]);
        let unrelated = coordinator.acquire(key(9, 9)).expect("unrelated permit");
        let intent = coordinator.begin_close_for_local(local_account);
        assert_eq!(intent.peer_count(), 0);
        drop(unrelated);
        coordinator.prune();

        assert!(matches!(
            coordinator.acquire(key(1, 2)),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));
        assert!(matches!(
            coordinator.acquire(key(1, 3)),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));
        drop(intent);

        assert!(coordinator.acquire(key(1, 2)).is_ok());
        assert!(coordinator.acquire(key(1, 3)).is_ok());
    }

    #[test]
    fn dropped_account_close_reopens_new_permits_but_old_stays_cancelled() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let existing_peer = key(1, 2);
        let new_peer = key(1, 3);
        let old = coordinator.acquire(existing_peer).expect("old permit");
        let intent = coordinator.begin_close_for_local(AccountId::from_bytes([1; 32]));

        assert!(old.is_cancelled());
        assert!(matches!(
            coordinator.acquire(new_peer),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));
        drop(intent);

        assert!(old.is_cancelled());
        assert!(coordinator.acquire(existing_peer).is_ok());
        assert!(coordinator.acquire(new_peer).is_ok());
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
        state.peer.fence.lock().expect("fence").generation = u64::MAX;

        let intent = coordinator.begin_close(peer);
        assert!(matches!(
            coordinator.acquire(peer),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));
        drop(intent);
        drop(state);
        assert!(coordinator.prune() >= 1);
        assert!(matches!(
            coordinator.acquire(peer),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));
    }

    #[test]
    fn parent_generation_overflow_fails_local_account_closed() {
        let coordinator = RelationshipDeliveryCoordinator::default();
        let peer = key(1, 2);
        let state = coordinator.state_for(peer);
        state.local.fence.lock().expect("fence").generation = u64::MAX;

        let intent = coordinator.begin_close_for_local(AccountId::from_bytes([1; 32]));
        assert!(matches!(
            coordinator.acquire(peer),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));
        assert!(matches!(
            coordinator.acquire(key(1, 3)),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));
        drop(intent);
        drop(state);
        assert!(coordinator.prune() >= 1);
        assert!(matches!(
            coordinator.acquire(peer),
            Err(RelationshipDeliveryClosed::ClosedBeforeStart)
        ));
    }
}
