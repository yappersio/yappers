//! Socket-free cancellation/crash tests model QUIC's implicit FIN on an un-reset Drop.
#![allow(clippy::unwrap_used)]
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
#[derive(Default)]
struct State {
    reset: AtomicBool,
    committed: AtomicBool,
    clean: AtomicBool,
    early: AtomicBool,
}
struct ImplicitFinish(Arc<State>);
impl AbortResponse for ImplicitFinish {
    fn abort_response(&mut self) {
        self.0.reset.store(true, Ordering::SeqCst);
    }
}
impl Drop for ImplicitFinish {
    fn drop(&mut self) {
        if !self.0.reset.load(Ordering::SeqCst) {
            self.0.clean.store(true, Ordering::SeqCst);
            self.0
                .early
                .store(!self.0.committed.load(Ordering::SeqCst), Ordering::SeqCst);
        }
    }
}

#[tokio::test]
async fn cancelling_before_durable_stage_resets_instead_of_implicitly_completing() {
    let state = Arc::new(State::default());
    let guard = ResponseGuard::new(ImplicitFinish(Arc::clone(&state)));
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let _guard = guard;
        let _ = entered.send(());
        std::future::pending::<()>().await;
    });
    waiting.await.unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(state.reset.load(Ordering::SeqCst));
    assert!(!state.clean.load(Ordering::SeqCst));
}

#[tokio::test]
async fn only_a_completed_durable_stage_can_release_empty_clean_completion() {
    let state = Arc::new(State::default());
    let copy = Arc::clone(&state);
    let guard = ResponseGuard::new(ImplicitFinish(Arc::clone(&state)));
    let (commit, staged) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let mut guard = guard;
        staged.await.unwrap();
        copy.committed.store(true, Ordering::SeqCst);
        guard.complete();
    });
    assert!(!state.clean.load(Ordering::SeqCst));
    commit.send(()).unwrap();
    task.await.unwrap();
    assert!(state.clean.load(Ordering::SeqCst));
    assert!(!state.reset.load(Ordering::SeqCst));
    assert!(!state.early.load(Ordering::SeqCst));
}

#[test]
fn a_failed_stage_never_emits_implicit_empty_completion() {
    let state = Arc::new(State::default());
    {
        let _guard = ResponseGuard::new(ImplicitFinish(Arc::clone(&state)));
    }
    assert!(state.reset.load(Ordering::SeqCst));
    assert!(!state.clean.load(Ordering::SeqCst));
}
