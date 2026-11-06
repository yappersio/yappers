//! RAM-only cancellation of this session's Space file fetches
//! (`DesktopState::scoped_cancel_attachment_fetch`), never a signed, wire or
//! stored record. The Space counterpart of `dm_fetch_cancellation`, keyed by
//! the exact file under the network activation and device that fetch it
//! rather than by a cancel handle: every fetch of one file shares one
//! cancellation, so a cancel ends each of them, and the entry leaves with the
//! last of them.
use hub_core::ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::sync::watch;

use super::NetworkOperationContext;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ScopedFetchScope {
    session: u64,
    activation: u64,
    account: AccountId,
    device: DeviceId,
    device_generation: u32,
    room: RoomId,
    channel: RoomChannelId,
    origin: RoomOperationId,
}

impl ScopedFetchScope {
    pub(super) fn new(
        context: NetworkOperationContext,
        room: RoomId,
        channel: RoomChannelId,
        origin: RoomOperationId,
    ) -> Self {
        Self {
            session: context.session_id,
            activation: context.network_generation,
            account: context.identity.account_id(),
            device: context.identity.device_id(),
            device_generation: context.identity.device_generation(),
            room,
            channel,
            origin,
        }
    }
}

/// Sticky: a fetch that looks after the cancel still sees it.
struct Cancellation(watch::Sender<bool>);

#[derive(Clone, Default)]
pub(super) struct ScopedFetchCancellations {
    entries: Arc<Mutex<BTreeMap<ScopedFetchScope, Arc<Cancellation>>>>,
}

/// One fetch's hold on its file's cancellation; dropped when the fetch ends.
pub(super) struct ScopedFetchLease {
    registry: ScopedFetchCancellations,
    scope: ScopedFetchScope,
    cancellation: Arc<Cancellation>,
}

impl ScopedFetchCancellations {
    fn entries(&self) -> MutexGuard<'_, BTreeMap<ScopedFetchScope, Arc<Cancellation>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn register(&self, scope: ScopedFetchScope) -> ScopedFetchLease {
        let cancellation = Arc::clone(
            self.entries()
                .entry(scope)
                .or_insert_with(|| Arc::new(Cancellation(watch::channel(false).0))),
        );
        ScopedFetchLease {
            registry: self.clone(),
            scope,
            cancellation,
        }
    }

    /// Ends every running fetch of the file; `false` when none runs. A fetch
    /// of it started afterwards runs uncancelled.
    pub(super) fn cancel(&self, scope: ScopedFetchScope) -> bool {
        let Some(cancellation) = self.entries().remove(&scope) else {
            return false;
        };
        cancellation.0.send_replace(true);
        true
    }
}

impl ScopedFetchLease {
    pub(super) async fn cancelled(&self) {
        // The sender lives in `self`, so the wait ends only on a cancel.
        let mut changes = self.cancellation.0.subscribe();
        let _ = changes.wait_for(|cancelled| *cancelled).await;
    }

    pub(super) fn is_cancelled(&self) -> bool {
        *self.cancellation.0.borrow()
    }
}

impl Drop for ScopedFetchLease {
    fn drop(&mut self) {
        let mut entries = self.registry.entries();
        // The map and this lease hold the last two references: no other
        // fetch of the file runs. A cancelled or newer entry is not this one.
        if entries
            .get(&self.scope)
            .is_some_and(|current| Arc::ptr_eq(current, &self.cancellation))
            && Arc::strong_count(&self.cancellation) == 2
        {
            entries.remove(&self.scope);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn scope(origin: u8) -> ScopedFetchScope {
        ScopedFetchScope {
            session: 1,
            activation: 1,
            account: AccountId::from_bytes([1; 32]),
            device: DeviceId::from_bytes([2; 32]),
            device_generation: 1,
            room: RoomId::from_bytes([3; 32]),
            channel: RoomChannelId::from_bytes([4; 32]),
            origin: RoomOperationId::from_bytes([origin; 32]),
        }
    }

    async fn ends(lease: &ScopedFetchLease) {
        tokio::time::timeout(Duration::from_secs(1), lease.cancelled())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_cancel_ends_every_fetch_of_the_file_and_stays_seen() {
        let registry = ScopedFetchCancellations::default();
        let first = registry.register(scope(5));
        let second = registry.register(scope(5));
        let other = registry.register(scope(6));
        assert!(registry.cancel(scope(5)));
        for _ in 0..2 {
            ends(&first).await;
            ends(&second).await;
        }
        assert!(!other.is_cancelled());
        assert!(!registry.cancel(scope(5)), "nothing of the file runs now");
        let again = registry.register(scope(5));
        assert!(
            !again.is_cancelled(),
            "a fetch started after the cancel runs"
        );
        drop((first, second));
        assert!(registry.cancel(scope(5)));
        ends(&again).await;
    }

    #[test]
    fn the_last_fetch_of_a_file_takes_its_entry_along() {
        let registry = ScopedFetchCancellations::default();
        let first = registry.register(scope(5));
        let second = registry.register(scope(5));
        drop(first);
        assert_eq!(registry.entries().len(), 1);
        drop(second);
        assert!(registry.entries().is_empty());
        assert!(!registry.cancel(scope(5)));
    }

    #[test]
    fn a_cancel_names_the_exact_file_activation_and_device() {
        let registry = ScopedFetchCancellations::default();
        let lease = registry.register(scope(5));
        let original = scope(5);
        let wrong = [
            ScopedFetchScope {
                session: 2,
                ..original
            },
            ScopedFetchScope {
                activation: 2,
                ..original
            },
            ScopedFetchScope {
                account: AccountId::from_bytes([9; 32]),
                ..original
            },
            ScopedFetchScope {
                device: DeviceId::from_bytes([9; 32]),
                ..original
            },
            ScopedFetchScope {
                device_generation: 2,
                ..original
            },
            ScopedFetchScope {
                room: RoomId::from_bytes([9; 32]),
                ..original
            },
            ScopedFetchScope {
                channel: RoomChannelId::from_bytes([9; 32]),
                ..original
            },
        ];
        for candidate in wrong {
            assert!(!registry.cancel(candidate));
        }
        assert!(!lease.is_cancelled());
    }
}
