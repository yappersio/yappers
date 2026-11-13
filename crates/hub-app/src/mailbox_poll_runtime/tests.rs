//! Observable scheduling, startup and cancellation bounds with no sockets or storage.
#![allow(clippy::unwrap_used)]
use super::*;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use tokio::sync::Notify;
mod startup;

struct Work {
    calls: AtomicUsize,
    active: Arc<AtomicUsize>,
    gate: Option<Arc<Notify>>,
    full: AtomicBool,
    items: AtomicU16,
    foreground: AtomicBool,
    retry_after_ms: AtomicU64,
    network_retry_after_ms: AtomicU64,
    failures: AtomicUsize,
}
impl Work {
    fn new(blocked: bool) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            active: Arc::new(AtomicUsize::new(0)),
            gate: blocked.then(|| Arc::new(Notify::new())),
            full: AtomicBool::new(false),
            items: AtomicU16::new(64),
            foreground: AtomicBool::new(true),
            retry_after_ms: AtomicU64::new(0),
            network_retry_after_ms: AtomicU64::new(0),
            failures: AtomicUsize::new(0),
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
    fn foreground(&self) -> bool {
        self.foreground.load(Ordering::SeqCst)
    }
    async fn receive(
        &self,
        _trigger: MailboxPollTrigger,
    ) -> Result<MailboxPollReport, MailboxInboxError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.active.fetch_add(1, Ordering::SeqCst);
        let _active = Active(Arc::clone(&self.active));
        if let Some(gate) = &self.gate {
            gate.notified().await;
        }
        if self
            .failures
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok()
        {
            return Err(crate::mailbox::fetch::FetchError::Deadline.into());
        }
        Ok(MailboxPollReport {
            stores_selected: 2,
            stores_connected: 2,
            items: self.items.load(Ordering::SeqCst),
            bodies: 1,
            acknowledged: 0,
            bounded_stop: self.full.load(Ordering::SeqCst),
            retry_after_ms: match self.retry_after_ms.swap(0, Ordering::SeqCst) {
                0 => None,
                delay => Some(delay),
            },
            network_retry_after_ms: match self.network_retry_after_ms.swap(0, Ordering::SeqCst) {
                0 => None,
                delay => Some(delay),
            },
            ..Default::default()
        })
    }
}
async fn settle() {
    for _ in 0..128 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn desktop_stops_a_page_that_made_no_progress_and_waits_for_its_rechecks() {
    let work = Work::new(false);
    work.full.store(true, Ordering::SeqCst);
    work.items.store(0, Ordering::SeqCst);
    let mut runtime = MailboxPollRuntime::spawn_work(
        Arc::clone(&work),
        MailboxPollRuntimeConfig {
            schedule: MailboxFetchSchedule::Desktop,
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 8);
    tokio::time::advance(Duration::from_secs(30)).await;
    settle().await;
    assert_eq!(
        work.calls.load(Ordering::SeqCst),
        16,
        "the 30 s recheck starts a fresh opportunity"
    );
    tokio::time::advance(Duration::from_secs(90)).await;
    settle().await;
    assert_eq!(
        work.calls.load(Ordering::SeqCst),
        24,
        "the 90 s recheck starts a fresh opportunity"
    );
    tokio::time::advance(Duration::from_secs(164)).await;
    settle().await;
    assert_eq!(
        work.calls.load(Ordering::SeqCst),
        24,
        "no further opportunity before the 300 s backstop"
    );
    tokio::time::advance(Duration::from_secs(16)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 32);
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn phone_retries_a_held_ciphertext_deadline_once_without_periodic_polling() {
    let work = Work::new(false);
    work.retry_after_ms.store(3000, Ordering::SeqCst);
    let mut runtime = MailboxPollRuntime::spawn_work(
        Arc::clone(&work),
        MailboxPollRuntimeConfig {
            schedule: MailboxFetchSchedule::Phone,
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 1);
    tokio::time::advance(Duration::from_millis(2999)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 1);
    tokio::time::advance(Duration::from_millis(1)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        runtime.subscribe().borrow().unwrap().trigger,
        MailboxPollTrigger::Due
    );
    tokio::time::advance(Duration::from_secs(86400)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn phone_foreground_trigger_drains_finitely_and_background_full_batches_do_not_spin() {
    let work = Work::new(false);
    work.full.store(true, Ordering::SeqCst);
    work.items.store(0, Ordering::SeqCst);
    work.foreground.store(false, Ordering::SeqCst);
    let mut runtime = MailboxPollRuntime::spawn_work(
        Arc::clone(&work),
        MailboxPollRuntimeConfig {
            schedule: MailboxFetchSchedule::Phone,
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 1);
    work.foreground.store(true, Ordering::SeqCst);
    runtime
        .push_handle()
        .trigger(MailboxPollTrigger::Foreground)
        .unwrap();
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 9);
    tokio::time::advance(Duration::from_secs(86400)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 9);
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
async fn pushes_during_an_active_turn_wait_for_one_fresh_turn() {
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
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    assert!(waiters.iter().all(|waiter| !waiter.is_finished()));
    work.gate.as_ref().unwrap().notify_waiters();
    for waiter in waiters {
        assert_eq!(waiter.await.unwrap().unwrap().items, 64);
    }
    assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_push_during_local_due_work_waits_for_a_network_turn() {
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
    work.gate.as_ref().unwrap().notify_waiters();
    settle().await;
    runtime
        .push_handle()
        .trigger(MailboxPollTrigger::Due)
        .unwrap();
    settle().await;
    let handle = runtime.push_handle();
    let push = tokio::spawn(async move { handle.poll_now().await });
    settle().await;
    work.gate.as_ref().unwrap().notify_waiters();
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 3);
    assert_ne!(
        runtime.subscribe().borrow().unwrap().trigger,
        MailboxPollTrigger::Due
    );
    assert!(!push.is_finished());
    work.gate.as_ref().unwrap().notify_waiters();
    assert_eq!(push.await.unwrap().unwrap().items, 64);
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

#[tokio::test(start_paused = true)]
async fn desktop_rechecks_shortly_after_startup_without_an_external_trigger() {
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
    tokio::time::advance(Duration::from_secs(29)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 1);
    tokio::time::advance(Duration::from_secs(1)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    tokio::time::advance(Duration::from_secs(89)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    tokio::time::advance(Duration::from_secs(1)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 3);
    assert_eq!(
        runtime.subscribe().borrow().unwrap().trigger,
        MailboxPollTrigger::Due
    );
    tokio::time::advance(Duration::from_secs(160)).await;
    settle().await;
    assert_eq!(
        work.calls.load(Ordering::SeqCst),
        3,
        "no further re-check before the 300 s backstop"
    );
    runtime.shutdown().await.unwrap();
}

struct ScriptedWork {
    calls: AtomicUsize,
    full_pages: usize,
    items_per_full: u16,
    acknowledged_per_full: u16,
}

impl ReceiveWork for ScriptedWork {
    fn foreground(&self) -> bool {
        true
    }
    async fn receive(
        &self,
        _trigger: MailboxPollTrigger,
    ) -> Result<MailboxPollReport, MailboxInboxError> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        let full = call < self.full_pages;
        Ok(MailboxPollReport {
            stores_selected: 2,
            stores_connected: 2,
            items: if full { self.items_per_full } else { 0 },
            acknowledged: if full { self.acknowledged_per_full } else { 0 },
            bounded_stop: full,
            ..Default::default()
        })
    }
}

#[tokio::test(start_paused = true)]
async fn a_full_page_that_made_progress_drains_a_backlog_until_it_is_empty() {
    let work = Arc::new(ScriptedWork {
        calls: AtomicUsize::new(0),
        full_pages: 20,
        items_per_full: 64,
        acknowledged_per_full: 64,
    });
    let mut runtime = MailboxPollRuntime::spawn_work(
        Arc::clone(&work),
        MailboxPollRuntimeConfig {
            schedule: MailboxFetchSchedule::Desktop,
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    for _ in 0..30 {
        tokio::time::advance(Duration::from_millis(50)).await;
        settle().await;
    }
    assert_eq!(
        work.calls.load(Ordering::SeqCst),
        21,
        "twenty full pages with progress and the short page after them"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn full_pages_that_made_no_progress_stop_after_eight_turns() {
    let work = Arc::new(ScriptedWork {
        calls: AtomicUsize::new(0),
        full_pages: 100,
        items_per_full: 0,
        acknowledged_per_full: 0,
    });
    let mut runtime = MailboxPollRuntime::spawn_work(
        Arc::clone(&work),
        MailboxPollRuntimeConfig {
            schedule: MailboxFetchSchedule::Desktop,
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 8);
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn full_pages_that_acknowledge_nothing_stop_after_max_turns() {
    let work = Arc::new(ScriptedWork {
        calls: AtomicUsize::new(0),
        full_pages: 20,
        items_per_full: 64,
        acknowledged_per_full: 0,
    });
    let mut runtime = MailboxPollRuntime::spawn_work(
        Arc::clone(&work),
        MailboxPollRuntimeConfig {
            schedule: MailboxFetchSchedule::Desktop,
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    for _ in 0..20 {
        tokio::time::advance(Duration::from_millis(50)).await;
        settle().await;
    }
    assert_eq!(
        work.calls.load(Ordering::SeqCst),
        8,
        "copies that are examined but not acknowledged are not progress"
    );
    runtime.shutdown().await.unwrap();
}
