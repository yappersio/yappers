//! Observable scheduling, startup and cancellation bounds with no sockets or storage.
#![allow(clippy::unwrap_used)]
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;

struct Work {
    calls: AtomicUsize,
    active: Arc<AtomicUsize>,
    gate: Option<Arc<Notify>>,
}
impl Work {
    fn new(blocked: bool) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            active: Arc::new(AtomicUsize::new(0)),
            gate: blocked.then(|| Arc::new(Notify::new())),
        })
    }
}
struct Active(Arc<AtomicUsize>);
impl Drop for Active {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
impl ReceiveWork for Work {
    async fn receive(&self) -> Result<MailboxPollReport, MailboxInboxError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.active.fetch_add(1, Ordering::SeqCst);
        let _active = Active(Arc::clone(&self.active));
        if let Some(gate) = &self.gate {
            gate.notified().await;
        }
        Ok(MailboxPollReport {
            stores_selected: 2,
            stores_connected: 2,
            items: 64,
            bodies: 1,
            acknowledged: 1,
            bounded_stop: true,
            ..Default::default()
        })
    }
}
async fn settle() {
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn desktop_backstop_is_five_minutes_and_a_full_opportunity_has_no_continuation() {
    let work = Work::new(false);
    let mut runtime = MailboxPollRuntime::spawn_work(
        Arc::clone(&work),
        MailboxPollRuntimeConfig {
            schedule: MailboxFetchSchedule::Desktop,
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 1);
    tokio::time::advance(Duration::from_secs(284)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 1);
    tokio::time::advance(Duration::from_secs(16)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn phone_has_no_timer_and_manual_work_remains_available() {
    let work = Work::new(false);
    let mut runtime = MailboxPollRuntime::spawn_work(
        Arc::clone(&work),
        MailboxPollRuntimeConfig {
            schedule: MailboxFetchSchedule::Phone,
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    settle().await;
    tokio::time::advance(Duration::from_secs(86400)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.poll_now().await.unwrap().items, 64);
    assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn startup_ack_does_not_wait_for_network_and_burst_waiters_share_active_work() {
    let work = Work::new(true);
    let mut runtime = MailboxPollRuntime::spawn_work(
        Arc::clone(&work),
        MailboxPollRuntimeConfig {
            schedule: MailboxFetchSchedule::Phone,
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    settle().await;
    let mut waiters = Vec::new();
    for _ in 0..8 {
        let handle = runtime.push_handle();
        waiters.push(tokio::spawn(async move { handle.poll_now().await }));
    }
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 1);
    work.gate.as_ref().unwrap().notify_waiters();
    for waiter in waiters {
        assert_eq!(waiter.await.unwrap().unwrap().items, 64);
    }
    assert_eq!(work.calls.load(Ordering::SeqCst), 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn shutdown_and_drop_abort_active_network_work_without_waiting_for_it() {
    for explicit in [true, false] {
        let work = Work::new(true);
        let mut runtime = MailboxPollRuntime::spawn_work(
            Arc::clone(&work),
            MailboxPollRuntimeConfig {
                schedule: MailboxFetchSchedule::Phone,
            },
        )
        .unwrap();
        runtime.wait_startup().await.unwrap();
        settle().await;
        assert_eq!(work.active.load(Ordering::SeqCst), 1);
        let began = tokio::time::Instant::now();
        if explicit {
            runtime.shutdown().await.unwrap();
        } else {
            drop(runtime);
        }
        settle().await;
        assert_eq!(work.active.load(Ordering::SeqCst), 0);
        assert!(began.elapsed() <= MAILBOX_FETCH_SHUTDOWN);
    }
}
