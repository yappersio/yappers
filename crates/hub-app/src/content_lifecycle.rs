use std::{
    fmt,
    sync::{Arc, Mutex},
};

use tokio::{sync::watch, time::Instant};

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

pub(crate) struct ContentLifecycle {
    operations: Mutex<OperationState>,
    operation_changes: watch::Sender<OperationState>,
}

impl ContentLifecycle {
    pub(crate) fn new() -> Arc<Self> {
        let initial = OperationState {
            admission: ContentAdmissionState::Open,
            active: 0,
        };
        let (operation_changes, _) = watch::channel(initial);
        Arc::new(Self {
            operations: Mutex::new(initial),
            operation_changes,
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

    /// Serializes the final SYNCHRONOUS source-CAS/reference transaction with a newly starting managed staging/fetch.
    /// Never holds the process state across an await; active operations and closed admission defer collection.
    pub(crate) fn when_idle<T>(&self, work: impl FnOnce() -> T) -> Option<T> {
        let state = self.operations.lock().ok()?;
        if state.admission != ContentAdmissionState::Open || state.active != 0 {
            return None;
        }
        let result = work();
        drop(state);
        Some(result)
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

impl fmt::Debug for ContentOperationLease {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ContentOperationLease([REDACTED])")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ContentAdmissionError {
    #[error("managed content operations are closed")]
    Closed,
    #[error("managed content operation capacity is exhausted")]
    CapacityExceeded,
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::Duration,
    };

    use super::*;
    use crate::content_blocking::BlockingContentTask;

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
}
