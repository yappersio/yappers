use std::{
    collections::VecDeque,
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use hub_store::ContentStagingCleanup;
use tokio::{sync::watch, time::Instant};

pub const MAX_PENDING_CONTENT_CLEANUPS: usize = 32;
const CLEANUP_RETRY_BASE: Duration = Duration::from_millis(100);
const CLEANUP_RETRY_MAX: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContentAdmissionState {
    Open,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OperationState {
    admission: ContentAdmissionState,
    active: usize,
}

struct CleanupEntry {
    cleanup: ContentCleanupOwner,
    attempts: u32,
    ready_at: Instant,
}

enum ContentCleanupOwner {
    Staging(ContentStagingCleanup),
    #[cfg(test)]
    Scripted {
        failures: Arc<std::sync::atomic::AtomicUsize>,
        first_attempt_thread: Option<Arc<Mutex<Option<std::thread::ThreadId>>>>,
    },
}

impl ContentCleanupOwner {
    fn retry(self) -> Result<(), Self> {
        match self {
            Self::Staging(cleanup) => cleanup.retry().map_err(Self::Staging),
            #[cfg(test)]
            Self::Scripted {
                failures,
                first_attempt_thread,
            } => {
                if let Some(first_attempt_thread) = &first_attempt_thread {
                    let mut observed = first_attempt_thread
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    observed.get_or_insert_with(|| std::thread::current().id());
                }
                let remaining = failures.load(std::sync::atomic::Ordering::Acquire);
                if remaining == 0 {
                    Ok(())
                } else {
                    failures.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
                    Err(Self::Scripted {
                        failures,
                        first_attempt_thread,
                    })
                }
            }
        }
    }
}

#[derive(Default)]
struct CleanupState {
    // Intentionally process-local: managed shutdown reports retained owners as degraded. Abrupt
    // process termination can still strand an opaque stage; no destination path is persisted.
    reserved: usize,
    in_flight: usize,
    queued: VecDeque<CleanupEntry>,
}

pub(crate) struct ContentLifecycle {
    operations: Mutex<OperationState>,
    operation_changes: watch::Sender<OperationState>,
    cleanup: Mutex<CleanupState>,
    cleanup_generation: watch::Sender<u64>,
}

impl ContentLifecycle {
    pub(crate) fn new() -> Arc<Self> {
        let initial = OperationState {
            admission: ContentAdmissionState::Open,
            active: 0,
        };
        let (operation_changes, _) = watch::channel(initial);
        let (cleanup_generation, _) = watch::channel(0);
        Arc::new(Self {
            operations: Mutex::new(initial),
            operation_changes,
            cleanup: Mutex::new(CleanupState::default()),
            cleanup_generation,
        })
    }

    pub(crate) fn begin(self: &Arc<Self>) -> Result<ContentOperationLease, ContentAdmissionError> {
        let mut state = self
            .operations
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if state.admission == ContentAdmissionState::Closed {
            return Err(ContentAdmissionError::Closed);
        }
        state.active = state
            .active
            .checked_add(1)
            .ok_or(ContentAdmissionError::CapacityExceeded)?;
        self.operation_changes.send_replace(*state);
        Ok(ContentOperationLease {
            _registration: Arc::new(ContentOperationRegistration {
                lifecycle: Arc::clone(self),
            }),
        })
    }

    pub(crate) fn close(&self) {
        let mut state = self
            .operations
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.admission = ContentAdmissionState::Closed;
        self.operation_changes.send_replace(*state);
    }

    pub(crate) async fn wait_for_drain(&self, deadline: Instant) -> bool {
        let mut changes = self.operation_changes.subscribe();
        loop {
            if changes.borrow_and_update().active == 0 {
                return true;
            }
            if tokio::time::timeout_at(deadline, changes.changed())
                .await
                .is_err()
            {
                return false;
            }
        }
    }

    fn finish_operation(&self) {
        let mut state = self
            .operations
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.active = state.active.saturating_sub(1);
        self.operation_changes.send_replace(*state);
    }

    pub(crate) fn reserve_cleanup(
        self: &Arc<Self>,
    ) -> Result<ContentCleanupReservation, ContentCleanupCapacityError> {
        let mut state = self
            .cleanup
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if state.reserved >= MAX_PENDING_CONTENT_CLEANUPS {
            return Err(ContentCleanupCapacityError);
        }
        state.reserved += 1;
        Ok(ContentCleanupReservation {
            lifecycle: Arc::clone(self),
            reserved: true,
        })
    }

    fn release_cleanup_reservation(&self) {
        let mut state = self
            .cleanup
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.reserved = state.reserved.saturating_sub(1);
        drop(state);
        self.publish_cleanup_change();
    }

    fn retain_cleanup(&self, cleanup: ContentCleanupOwner) {
        let mut state = self
            .cleanup
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.queued.push_back(CleanupEntry {
            cleanup,
            attempts: 0,
            ready_at: Instant::now(),
        });
        drop(state);
        self.publish_cleanup_change();
    }

    fn take_cleanup(&self, force: bool) -> Option<CleanupEntry> {
        let mut state = self
            .cleanup
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let now = Instant::now();
        let index = state
            .queued
            .iter()
            .position(|entry| force || entry.ready_at <= now)?;
        let entry = state
            .queued
            .remove(index)
            .expect("selected cleanup entry remains queued");
        state.in_flight += 1;
        Some(entry)
    }

    fn finish_cleanup(self: &Arc<Self>, entry: CleanupEntry) {
        let CleanupEntry {
            cleanup, attempts, ..
        } = entry;
        let result = cleanup.retry();
        let mut state = self
            .cleanup
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.in_flight = state.in_flight.saturating_sub(1);
        match result {
            Ok(()) => state.reserved = state.reserved.saturating_sub(1),
            Err(cleanup) => {
                let attempts = attempts.saturating_add(1);
                state.queued.push_back(CleanupEntry {
                    cleanup,
                    attempts,
                    ready_at: Instant::now() + cleanup_backoff(attempts),
                });
            }
        }
        drop(state);
        self.publish_cleanup_change();
    }

    pub(crate) async fn retry_cleanup_batch(self: &Arc<Self>, limit: usize, force: bool) {
        for _ in 0..limit {
            let Some(entry) = self.take_cleanup(force) else {
                break;
            };
            let lifecycle = Arc::clone(self);
            let task = tokio::task::spawn_blocking(move || lifecycle.finish_cleanup(entry));
            let _ = task.await;
        }
    }

    pub(crate) async fn drain_cleanup(self: &Arc<Self>, deadline: Instant) -> bool {
        let mut changes = self.cleanup_generation.subscribe();
        loop {
            if self.pending_cleanup_count() == 0 {
                return true;
            }
            if tokio::time::timeout_at(
                deadline,
                self.retry_cleanup_batch(MAX_PENDING_CONTENT_CLEANUPS, true),
            )
            .await
            .is_err()
            {
                return false;
            }
            if self.pending_cleanup_count() == 0 {
                return true;
            }
            if tokio::time::timeout_at(deadline, changes.changed())
                .await
                .is_err()
            {
                return false;
            }
        }
    }

    pub(crate) fn pending_cleanup_count(&self) -> usize {
        self.cleanup
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .reserved
    }

    pub(crate) fn subscribe_cleanup(&self) -> watch::Receiver<u64> {
        self.cleanup_generation.subscribe()
    }

    fn publish_cleanup_change(&self) {
        let generation = (*self.cleanup_generation.borrow()).wrapping_add(1);
        self.cleanup_generation.send_replace(generation);
    }
}

fn cleanup_backoff(attempts: u32) -> Duration {
    let exponent = attempts.min(6);
    CLEANUP_RETRY_BASE
        .saturating_mul(1_u32 << exponent)
        .min(CLEANUP_RETRY_MAX)
}

struct ContentOperationRegistration {
    lifecycle: Arc<ContentLifecycle>,
}

impl Drop for ContentOperationRegistration {
    fn drop(&mut self) {
        self.lifecycle.finish_operation();
    }
}

/// One managed content operation. Clones share one active lifecycle registration.
#[derive(Clone)]
pub struct ContentOperationLease {
    _registration: Arc<ContentOperationRegistration>,
}

impl ContentOperationLease {
    pub(crate) fn belongs_to(&self, lifecycle: &Arc<ContentLifecycle>) -> bool {
        Arc::ptr_eq(&self._registration.lifecycle, lifecycle)
    }
}

impl fmt::Debug for ContentOperationLease {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ContentOperationLease([REDACTED])")
    }
}

/// One pre-publication slot for possible hidden-stage cleanup ownership.
pub struct ContentCleanupReservation {
    lifecycle: Arc<ContentLifecycle>,
    reserved: bool,
}

impl ContentCleanupReservation {
    pub(crate) fn retain(mut self, cleanup: ContentStagingCleanup) {
        self.lifecycle
            .retain_cleanup(ContentCleanupOwner::Staging(cleanup));
        self.reserved = false;
    }

    #[cfg(test)]
    fn retain_scripted(mut self, failures: Arc<std::sync::atomic::AtomicUsize>) {
        self.lifecycle
            .retain_cleanup(ContentCleanupOwner::Scripted {
                failures,
                first_attempt_thread: None,
            });
        self.reserved = false;
    }

    #[cfg(test)]
    fn retain_observed_scripted(
        mut self,
        failures: Arc<std::sync::atomic::AtomicUsize>,
        first_attempt_thread: Arc<Mutex<Option<std::thread::ThreadId>>>,
    ) {
        self.lifecycle
            .retain_cleanup(ContentCleanupOwner::Scripted {
                failures,
                first_attempt_thread: Some(first_attempt_thread),
            });
        self.reserved = false;
    }
}

impl Drop for ContentCleanupReservation {
    fn drop(&mut self) {
        if self.reserved {
            self.lifecycle.release_cleanup_reservation();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ContentAdmissionError {
    #[error("managed content operations are closed")]
    Closed,
    #[error("managed content operation capacity is exhausted")]
    CapacityExceeded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("pending content cleanup capacity is exhausted")]
pub struct ContentCleanupCapacityError;

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        thread,
        time::Duration,
    };

    use super::*;
    use crate::content_finalize::supervisor::BlockingContentTask;

    #[tokio::test]
    async fn admission_closes_and_clone_shares_one_lossless_registration() {
        let lifecycle = ContentLifecycle::new();
        let lease = lifecycle.begin().unwrap();
        let clone = lease.clone();
        lifecycle.close();
        assert_eq!(
            lifecycle.begin().unwrap_err(),
            ContentAdmissionError::Closed
        );

        drop(lease);
        assert!(
            !lifecycle
                .wait_for_drain(Instant::now() + Duration::from_millis(1))
                .await
        );
        drop(clone);
        assert!(
            lifecycle
                .wait_for_drain(Instant::now() + Duration::from_secs(1))
                .await
        );
    }

    #[test]
    fn cleanup_capacity_is_reserved_before_publication() {
        let lifecycle = ContentLifecycle::new();
        let reservations = (0..MAX_PENDING_CONTENT_CLEANUPS)
            .map(|_| lifecycle.reserve_cleanup().unwrap())
            .collect::<Vec<_>>();
        assert!(lifecycle.reserve_cleanup().is_err());
        drop(reservations);
        assert_eq!(lifecycle.pending_cleanup_count(), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn detached_blocking_worker_retains_shared_lease_after_caller_drop() {
        let lifecycle = ContentLifecycle::new();
        let lease = lifecycle.begin().unwrap();
        let worker_lease = lease.clone();
        let started = Arc::new(AtomicBool::new(false));
        let worker_started = Arc::clone(&started);
        let task: BlockingContentTask<(), ()> = BlockingContentTask::spawn(move |cancelled| {
            let _content_operation = worker_lease;
            worker_started.store(true, Ordering::Release);
            while !cancelled.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(2));
            }
            Ok(())
        });
        while !started.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }

        lifecycle.close();
        drop(lease);
        assert!(
            !lifecycle
                .wait_for_drain(Instant::now() + Duration::from_millis(1))
                .await
        );
        drop(task);
        assert!(
            lifecycle
                .wait_for_drain(Instant::now() + Duration::from_secs(1))
                .await
        );
    }

    #[tokio::test]
    async fn cleanup_failure_retains_owner_until_retry_succeeds() {
        let lifecycle = ContentLifecycle::new();
        let failures = Arc::new(AtomicUsize::new(1));
        lifecycle
            .reserve_cleanup()
            .unwrap()
            .retain_scripted(Arc::clone(&failures));

        lifecycle.retry_cleanup_batch(1, true).await;
        assert_eq!(lifecycle.pending_cleanup_count(), 1);
        lifecycle.retry_cleanup_batch(1, true).await;
        assert_eq!(lifecycle.pending_cleanup_count(), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cleanup_retention_defers_first_attempt_to_blocking_runtime() {
        let lifecycle = ContentLifecycle::new();
        let failures = Arc::new(AtomicUsize::new(0));
        let first_attempt_thread = Arc::new(Mutex::new(None));
        let caller_thread = std::thread::current().id();
        lifecycle
            .reserve_cleanup()
            .unwrap()
            .retain_observed_scripted(Arc::clone(&failures), Arc::clone(&first_attempt_thread));

        assert!(
            first_attempt_thread
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .is_none(),
            "retention must not attempt filesystem cleanup"
        );
        lifecycle.retry_cleanup_batch(1, true).await;
        let attempted_on = first_attempt_thread
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .expect("blocking cleanup lane must record its first attempt");
        assert_ne!(attempted_on, caller_thread);
        assert_eq!(lifecycle.pending_cleanup_count(), 0);
    }

    #[tokio::test]
    async fn final_cleanup_deadline_reports_degraded_without_losing_owner() {
        let lifecycle = ContentLifecycle::new();
        let failures = Arc::new(AtomicUsize::new(usize::MAX));
        lifecycle
            .reserve_cleanup()
            .unwrap()
            .retain_scripted(Arc::clone(&failures));

        assert!(
            !lifecycle
                .drain_cleanup(Instant::now() + Duration::from_millis(1))
                .await
        );
        assert_eq!(lifecycle.pending_cleanup_count(), 1);

        failures.store(0, Ordering::Release);
        assert!(
            lifecycle
                .drain_cleanup(Instant::now() + Duration::from_secs(1))
                .await
        );
        assert_eq!(lifecycle.pending_cleanup_count(), 0);
    }
}
