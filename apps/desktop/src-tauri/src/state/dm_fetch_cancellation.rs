//! RAM-only ownership for a DM fetch. Never a signed, wire, stored transfer record.
use hub_core::ids::{AccountId, ContentId, DeliveryId, DeviceId};
use hub_crypto::{EntropyError, EntropySource};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::sync::watch;

/// Sticky operation cancellation, using the desktop's existing Tokio runtime.
/// A late subscriber observes cancellation as well as an already-waiting one.
pub(crate) struct DmFetchCancellation {
    state: watch::Sender<bool>,
}

impl DmFetchCancellation {
    fn new() -> Self {
        let (state, _) = watch::channel(false);
        Self { state }
    }

    fn cancel(&self) {
        self.state.send_replace(true);
    }

    pub(crate) async fn cancelled(&self) {
        let mut changes = self.state.subscribe();
        loop {
            if *changes.borrow_and_update() {
                return;
            }
            if changes.changed().await.is_err() {
                return;
            }
        }
    }

    #[cfg(test)]
    fn is_cancelled(&self) -> bool {
        *self.state.borrow()
    }
}

const MAX_RUNNING_DM_FETCHES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DmFetchScope {
    pub session: u64,
    pub activation: u64,
    pub account: AccountId,
    pub device: DeviceId,
    pub device_generation: u32,
    pub peer: AccountId,
    pub delivery: DeliveryId,
    pub content: ContentId,
}

#[derive(Clone)]
struct Entry {
    id: [u8; 16],
    cancellation: Arc<DmFetchCancellation>,
}

#[derive(Clone, Default)]
pub(crate) struct DmFetchCancellationRegistry {
    state: Arc<Mutex<RegistryState>>,
}

#[derive(Default)]
struct RegistryState {
    next_generation: u64,
    entries: BTreeMap<DmFetchScope, Entry>,
}

pub(crate) struct DmFetchLease {
    registry: DmFetchCancellationRegistry,
    scope: DmFetchScope,
    entry: Entry,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum DmFetchRegistrationError {
    #[error("DM fetch operation capacity is exhausted")]
    Capacity,
    #[error("entropy did not produce a fresh nonzero DM fetch handle")]
    InvalidEntropy,
    #[error("DM fetch operation generation is exhausted")]
    GenerationExhausted,
    #[error(transparent)]
    Entropy(#[from] EntropyError),
}

impl DmFetchCancellationRegistry {
    pub(crate) fn register(
        &self,
        scope: DmFetchScope,
        entropy: &mut impl EntropySource,
    ) -> Result<DmFetchLease, DmFetchRegistrationError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.entries.contains_key(&scope) && state.entries.len() >= MAX_RUNNING_DM_FETCHES {
            return Err(DmFetchRegistrationError::Capacity);
        }
        let generation = state
            .next_generation
            .checked_add(1)
            .ok_or(DmFetchRegistrationError::GenerationExhausted)?;
        let mut id = [0; 16];
        entropy.fill(&mut id[8..])?;
        if id[8..].iter().all(|byte| *byte == 0) {
            return Err(DmFetchRegistrationError::InvalidEntropy);
        }
        id[..8].copy_from_slice(&generation.to_be_bytes());
        state.next_generation = generation;
        let entry = Entry {
            id,
            cancellation: Arc::new(DmFetchCancellation::new()),
        };
        // A new call supersedes only the exact same peer/delivery/content/device scope.
        // It cannot erase a different waiter's scope sharing only the physical hash/content id.
        if let Some(previous) = state.entries.insert(scope, entry.clone()) {
            previous.cancellation.cancel();
        }
        Ok(DmFetchLease {
            registry: self.clone(),
            scope,
            entry,
        })
    }

    pub(crate) fn cancel(&self, scope: DmFetchScope, id: [u8; 16]) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = state.entries.get(&scope).filter(|entry| entry.id == id) else {
            return false;
        };
        entry.cancellation.cancel();
        true
    }

    pub(crate) fn cancel_all(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        for entry in state.entries.values() {
            entry.cancellation.cancel();
        }
        state.entries.clear(); // The generation never resets, even across cancellation of the activation.
    }
}

impl DmFetchLease {
    pub(crate) const fn id(&self) -> [u8; 16] {
        self.entry.id
    }
    pub(crate) fn cancellation(&self) -> &DmFetchCancellation {
        &self.entry.cancellation
    }
}

impl Drop for DmFetchLease {
    fn drop(&mut self) {
        let mut state = self
            .registry
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state
            .entries
            .get(&self.scope)
            .is_some_and(|entry| Arc::ptr_eq(&entry.cancellation, &self.entry.cancellation))
        {
            state.entries.remove(&self.scope);
        }
        self.entry.cancellation.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Entropy(u8);
    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }
    fn scope() -> DmFetchScope {
        DmFetchScope {
            session: 1,
            activation: 1,
            account: AccountId::from_bytes([1; 32]),
            device: DeviceId::from_bytes([2; 32]),
            device_generation: 1,
            peer: AccountId::from_bytes([3; 32]),
            delivery: DeliveryId::from_bytes([4; 16]),
            content: ContentId::from_bytes([5; 32]),
        }
    }

    #[tokio::test]
    async fn cancellation_before_wait_remains_sticky_for_each_late_subscriber() {
        let registry = DmFetchCancellationRegistry::default();
        let operation = scope();
        let lease = registry.register(operation, &mut Entropy(9)).unwrap();
        assert!(registry.cancel(operation, lease.id()));
        for _ in 0..2 {
            tokio::time::timeout(
                std::time::Duration::from_secs(1),
                lease.cancellation().cancelled(),
            )
            .await
            .unwrap();
        }
        assert!(lease.cancellation().is_cancelled());
    }
    #[test]
    fn old_cancel_and_old_drop_cannot_retire_replacement_fetch() {
        let registry = DmFetchCancellationRegistry::default();
        let mut entropy = Entropy(1);
        let first = registry.register(scope(), &mut entropy).unwrap();
        let old_id = first.id();
        let replacement = registry.register(scope(), &mut entropy).unwrap();
        assert!(first.cancellation().is_cancelled());
        assert!(!registry.cancel(scope(), old_id));
        drop(first);
        assert!(!replacement.cancellation().is_cancelled());
        assert!(registry.cancel(scope(), replacement.id()));
        assert!(replacement.cancellation().is_cancelled());
        drop(replacement);
        assert!(registry.state.lock().unwrap().entries.is_empty());
    }
    #[test]
    fn cancel_is_bound_to_account_device_peer_delivery_and_content() {
        let registry = DmFetchCancellationRegistry::default();
        let lease = registry.register(scope(), &mut Entropy(1)).unwrap();
        let original = scope();
        let wrong = [
            DmFetchScope {
                session: 2,
                ..original
            },
            DmFetchScope {
                activation: 2,
                ..original
            },
            DmFetchScope {
                account: AccountId::from_bytes([6; 32]),
                ..original
            },
            DmFetchScope {
                device: DeviceId::from_bytes([6; 32]),
                ..original
            },
            DmFetchScope {
                device_generation: 2,
                ..original
            },
            DmFetchScope {
                peer: AccountId::from_bytes([6; 32]),
                ..original
            },
            DmFetchScope {
                delivery: DeliveryId::from_bytes([6; 16]),
                ..original
            },
            DmFetchScope {
                content: ContentId::from_bytes([6; 32]),
                ..original
            },
        ];
        for candidate in wrong {
            assert!(!registry.cancel(candidate, lease.id()));
        }
        assert!(!lease.cancellation().is_cancelled());
    }
    #[tokio::test]
    async fn cancellation_drops_pending_guard_connect_or_transfer_future() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Pending(Arc<AtomicUsize>);
        impl std::future::Future for Pending {
            type Output = ();
            fn poll(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
            ) -> std::task::Poll<()> {
                std::task::Poll::Pending
            }
        }
        impl Drop for Pending {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        for _stage in ["guard", "connect", "transfer"] {
            let registry = DmFetchCancellationRegistry::default();
            let lease = registry.register(scope(), &mut Entropy(1)).unwrap();
            let dropped = Arc::new(AtomicUsize::new(0));
            let work = Pending(Arc::clone(&dropped));
            assert!(registry.cancel(scope(), lease.id()));
            tokio::select! { biased; _ = lease.cancellation().cancelled() => {}, () = work => panic!("pending work completed") }
            assert_eq!(dropped.load(Ordering::SeqCst), 1);
        }
    }
    #[test]
    fn shutdown_cancels_all_and_old_completion_does_not_remove_new_activation() {
        let registry = DmFetchCancellationRegistry::default();
        let mut entropy = Entropy(1);
        let old = registry.register(scope(), &mut entropy).unwrap();
        registry.cancel_all();
        assert!(old.cancellation().is_cancelled());
        let fresh_scope = DmFetchScope {
            activation: 2,
            ..scope()
        };
        let replacement = registry.register(fresh_scope, &mut entropy).unwrap();
        drop(old);
        assert!(!replacement.cancellation().is_cancelled());
        assert!(!registry.cancel(scope(), replacement.id()));
        assert!(registry.cancel(fresh_scope, replacement.id()));
    }
    #[test]
    fn repeated_entropy_after_retirement_cannot_reuse_a_cancel_handle() {
        let registry = DmFetchCancellationRegistry::default();
        let old = registry.register(scope(), &mut Entropy(1)).unwrap();
        let id = old.id();
        drop(old);
        let replacement = registry.register(scope(), &mut Entropy(1)).unwrap();
        assert_ne!(id, replacement.id());
        assert!(!registry.cancel(scope(), id));
        registry.state.lock().unwrap().next_generation = u64::MAX;
        assert!(matches!(
            registry.register(scope(), &mut Entropy(1)),
            Err(DmFetchRegistrationError::GenerationExhausted)
        ));
        assert!(!replacement.cancellation().is_cancelled());
    }
}
