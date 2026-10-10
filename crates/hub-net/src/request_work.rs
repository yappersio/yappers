//! Backlog item 7h: solving the proof of work a recipient or a mailbox asks, off the async
//! runtime (`hub_crypto::work`).

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use hub_core::request_work::RequestWork;
use hub_crypto::{OsEntropy, WorkChallenge, WorkError, WorkParams, solve_work};

/// Work of at least `work_bits` for `challenge`, solved on a blocking thread: up to about half
/// a minute at the most a sender is asked. `None` when the solver missed or its thread failed.
/// Dropping the future stops the solver.
pub async fn solve_request_work(
    challenge: WorkChallenge,
    work_bits: u8,
) -> Result<Option<RequestWork>, WorkError> {
    struct CancelOnDrop(Arc<AtomicBool>);
    impl Drop for CancelOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let cancel = CancelOnDrop(Arc::new(AtomicBool::new(false)));
    let solver_cancel = Arc::clone(&cancel.0);
    tokio::task::spawn_blocking(move || {
        solve_work(
            WorkParams::STANDARD,
            &challenge,
            work_bits,
            &mut OsEntropy,
            &solver_cancel,
        )
    })
    .await
    .unwrap_or(Ok(None))
}
