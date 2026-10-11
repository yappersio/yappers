//! Owned blocking work used by current DM preview, inspection and export.
//! Dropping the handle signals the worker; a held operation guard remains owned
//! by the worker until it actually stops. This module has no stored transfer API.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::task::JoinHandle;

pub(crate) struct BlockingContentTask<T, E> {
    handle: Option<JoinHandle<Result<T, E>>>,
    cancelled: Arc<AtomicBool>,
}

impl<T: Send + 'static, E: Send + 'static> BlockingContentTask<T, E> {
    pub(crate) fn spawn<F>(work: F) -> Self
    where
        F: FnOnce(Arc<AtomicBool>) -> Result<T, E> + Send + 'static,
    {
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let handle = tokio::task::spawn_blocking(move || work(worker_cancelled));
        Self {
            handle: Some(handle),
            cancelled,
        }
    }

    pub(crate) async fn wait(mut self) -> Result<Result<T, E>, tokio::task::JoinError> {
        self.handle
            .take()
            .expect("blocking content task retains its handle")
            .await
    }
}

impl<T, E> Drop for BlockingContentTask<T, E> {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::atomic::AtomicBool, thread, time::Duration};
    #[tokio::test]
    async fn dropping_task_signals_worker_to_stop() {
        let (release, released) = std::sync::mpsc::channel();
        let mut task: BlockingContentTask<(), std::io::Error> =
            BlockingContentTask::spawn(move |cancelled| {
                // Observe cancellation at a controlled boundary, whether the blocking pool
                // starts this worker before or after Drop. No scheduler deadline is involved.
                released.recv().unwrap();
                assert!(cancelled.load(Ordering::Acquire));
                Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "cancelled worker",
                ))
            });
        let worker = task.handle.take().unwrap();
        drop(task);
        release.send(()).unwrap();
        assert_eq!(
            worker.await.unwrap().unwrap_err().kind(),
            std::io::ErrorKind::Interrupted
        );
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dropped_task_retains_operation_guard_until_worker_stops() {
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let guard = Arc::clone(&lock).lock_owned().await;
        let started = Arc::new(AtomicBool::new(false));
        let worker_started = Arc::clone(&started);
        let task: BlockingContentTask<(), std::io::Error> =
            BlockingContentTask::spawn(move |cancelled| {
                worker_started.store(true, Ordering::Release);
                while !cancelled.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(5));
                }
                thread::sleep(Duration::from_millis(100));
                drop(guard);
                Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "cancelled worker",
                ))
            });
        while !started.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        drop(task);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), Arc::clone(&lock).lock_owned())
                .await
                .is_err()
        );
        tokio::time::timeout(Duration::from_secs(1), lock.lock_owned())
            .await
            .unwrap();
    }
}
