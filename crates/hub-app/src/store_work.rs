//! Synchronous store work reached from async code (R-DESK-1): a rebuild, a
//! page of history, an enqueue. Run inline on a runtime worker, a long one
//! keeps every other task queued on that worker -- the endpoint's and the
//! sessions' among them -- waiting until it ends.
//!
//! [`run_store_work`] is the one way async code runs such work. On a
//! multi-thread runtime, the app's, it runs the work in place and hands the
//! worker's other tasks to another thread meanwhile (`block_in_place`), so it
//! needs no `'static` closure and may borrow what the caller holds. On a
//! current-thread runtime (unit tests) and off any runtime it runs inline.

use tokio::runtime::{Handle, RuntimeFlavor};

/// Runs `work`, which blocks on the store, without stalling the async
/// runtime it is called from (see the module doc).
pub fn run_store_work<T>(work: impl FnOnce() -> T) -> T {
    match Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(work)
        }
        _ => work(),
    }
}

#[cfg(test)]
mod tests {
    use super::run_store_work;

    #[test]
    fn work_off_any_runtime_runs_inline() {
        assert_eq!(run_store_work(|| 7), 7);
    }

    #[tokio::test]
    async fn work_on_a_current_thread_runtime_runs_inline() {
        let thread = std::thread::current().id();
        assert_eq!(run_store_work(|| std::thread::current().id()), thread);
    }

    /// A worker running store work leaves its other tasks to the pool: on a
    /// one-worker runtime, a task spawned while the work blocks still runs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn work_on_a_multi_thread_runtime_lets_other_tasks_run() {
        let wait = std::time::Duration::from_secs(5);
        let (entered, entered_rx) = std::sync::mpsc::channel();
        let (released, released_rx) = std::sync::mpsc::channel();
        let blocker = tokio::spawn(async move {
            run_store_work(|| {
                let _ = entered.send(());
                released_rx.recv_timeout(wait).is_ok()
            })
        });
        entered_rx
            .recv_timeout(wait)
            .expect("the store work must start");
        tokio::spawn(async move {
            let _ = released.send(());
        })
        .await
        .unwrap();
        assert!(
            blocker.await.unwrap(),
            "the other task must run while store work blocks"
        );
    }
}
