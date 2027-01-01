//! Observable scheduling, startup and cancellation bounds with no sockets or storage.
#![allow(clippy::unwrap_used)]
use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering},
};
use tokio::sync::Notify;
mod startup;

struct Work {
    calls: AtomicUsize,
    triggers: Mutex<Vec<MailboxPollTrigger>>,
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
            triggers: Mutex::new(Vec::new()),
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
    /// What began each opportunity so far, in order.
    fn triggers(&self) -> Vec<MailboxPollTrigger> {
        self.triggers.lock().unwrap().clone()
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
        trigger: MailboxPollTrigger,
    ) -> Result<MailboxPollReport, MailboxInboxError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.triggers.lock().unwrap().push(trigger);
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
        let stores = if trigger.uses_network() { 2 } else { 0 };
        Ok(MailboxPollReport {
            stores_selected: stores,
            stores_connected: stores,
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
        work.triggers(),
        [
            MailboxPollTrigger::Startup,
            MailboxPollTrigger::Recheck,
            MailboxPollTrigger::Recheck,
        ]
    );
    let last = runtime.subscribe().borrow().unwrap();
    assert!(
        matches!(last.outcome, MailboxPollRuntimeOutcome::Completed(report) if report.stores_connected > 0),
        "a recheck asks the mailboxes"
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

async fn started(work: &Arc<Work>, schedule: MailboxFetchSchedule) -> MailboxPollRuntime {
    let mut runtime =
        MailboxPollRuntime::spawn_work(Arc::clone(work), MailboxPollRuntimeConfig { schedule })
            .unwrap();
    runtime.wait_startup().await.unwrap();
    settle().await;
    runtime
}

/// Lets the opportunity held at the gate finish.
async fn release(work: &Arc<Work>) {
    work.gate.as_ref().unwrap().notify_waiters();
    settle().await;
}

async fn pass(time: Duration) {
    tokio::time::advance(time).await;
    settle().await;
}

#[tokio::test(start_paused = true)]
async fn a_recheck_due_with_a_local_replay_makes_one_network_run() {
    let work = Work::new(false);
    work.retry_after_ms.store(30_000, Ordering::SeqCst);
    let runtime = started(&work, MailboxFetchSchedule::Desktop).await;
    pass(Duration::from_secs(30)).await;
    assert_eq!(
        work.triggers(),
        [MailboxPollTrigger::Startup, MailboxPollTrigger::Recheck]
    );
    pass(Duration::from_secs(89)).await;
    assert_eq!(work.triggers().len(), 2, "the replay was covered");
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_local_replay_stays_local_and_moves_no_recheck() {
    let work = Work::new(false);
    work.retry_after_ms.store(10_000, Ordering::SeqCst);
    let runtime = started(&work, MailboxFetchSchedule::Desktop).await;
    pass(Duration::from_secs(10)).await;
    assert_eq!(
        work.triggers(),
        [MailboxPollTrigger::Startup, MailboxPollTrigger::Due]
    );
    pass(Duration::from_secs(20)).await;
    assert_eq!(
        work.triggers(),
        [
            MailboxPollTrigger::Startup,
            MailboxPollTrigger::Due,
            MailboxPollTrigger::Recheck,
        ],
        "the recheck keeps its own deadline"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_reconnect_starts_the_rechecks_anew_even_behind_another_wake() {
    let work = Work::new(true);
    let runtime = started(&work, MailboxFetchSchedule::Desktop).await;
    release(&work).await;
    pass(Duration::from_secs(30)).await;
    release(&work).await;
    pass(Duration::from_secs(90)).await;
    // The last recheck still runs: the reconnect queues behind it, then a manual wake.
    let handle = runtime.push_handle();
    handle.trigger(MailboxPollTrigger::Reconnect).unwrap();
    handle.trigger(MailboxPollTrigger::Manual).unwrap();
    settle().await;
    release(&work).await;
    pass(Duration::from_millis(1)).await;
    release(&work).await;
    assert_eq!(
        work.triggers(),
        [
            MailboxPollTrigger::Startup,
            MailboxPollTrigger::Recheck,
            MailboxPollTrigger::Recheck,
            MailboxPollTrigger::Manual,
        ]
    );
    pass(Duration::from_secs(30)).await;
    release(&work).await;
    pass(Duration::from_secs(90)).await;
    assert_eq!(
        work.triggers()[4..],
        [MailboxPollTrigger::Recheck, MailboxPollTrigger::Recheck]
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn an_explicit_fetch_keeps_a_local_replay_that_is_not_due_yet() {
    let work = Work::new(false);
    work.retry_after_ms.store(3_000, Ordering::SeqCst);
    let runtime = started(&work, MailboxFetchSchedule::Phone).await;
    pass(Duration::from_secs(1)).await;
    runtime.poll_now().await.unwrap();
    pass(Duration::from_secs(2)).await;
    assert_eq!(
        work.triggers(),
        [
            MailboxPollTrigger::Startup,
            MailboxPollTrigger::Manual,
            MailboxPollTrigger::Due,
        ]
    );
    pass(Duration::from_secs(86_400)).await;
    assert_eq!(work.triggers().len(), 3, "a phone never polls");
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_failed_fetch_hands_the_local_replay_it_covered_back_once() {
    let work = Work::new(false);
    work.foreground.store(false, Ordering::SeqCst);
    work.retry_after_ms.store(3_000, Ordering::SeqCst);
    let runtime = started(&work, MailboxFetchSchedule::Phone).await;
    // The wake and the deadline are both ready when the actor runs next; the wake goes first.
    work.failures.store(2, Ordering::SeqCst);
    runtime
        .push_handle()
        .trigger(MailboxPollTrigger::Manual)
        .unwrap();
    pass(Duration::from_secs(3)).await;
    assert_eq!(
        work.triggers(),
        [MailboxPollTrigger::Startup, MailboxPollTrigger::Manual]
    );
    pass(run::LOCAL_REPLAY_RETRY).await;
    assert_eq!(work.triggers()[2..], [MailboxPollTrigger::Due]);
    pass(Duration::from_secs(86_400)).await;
    assert_eq!(work.triggers().len(), 3, "a failed local run never loops");
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_local_replay_leaves_a_waiting_network_retry_on_the_network() {
    let work = Work::new(false);
    work.retry_after_ms.store(2_000, Ordering::SeqCst);
    work.network_retry_after_ms.store(5_000, Ordering::SeqCst);
    let runtime = started(&work, MailboxFetchSchedule::Phone).await;
    pass(Duration::from_secs(2)).await;
    pass(Duration::from_secs(3)).await;
    assert_eq!(
        work.triggers(),
        [
            MailboxPollTrigger::Startup,
            MailboxPollTrigger::Due,
            MailboxPollTrigger::Startup,
        ]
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
