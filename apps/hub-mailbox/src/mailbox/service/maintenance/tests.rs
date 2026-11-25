//! Failed and idle maintenance backs off while foreground hinting stays nonblocking.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::mailbox::{
    ServiceConfig, preparation::WorkPools, scheduler, tests::fixture::Fixture, work::WorkPolicy,
};
use hub_mailbox_store::MaintenanceCursor;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize},
};

fn shared(f: &Fixture, clock: crate::mailbox::ClockSource) -> Arc<Shared> {
    let original = &f.service.shared;
    Arc::new(Shared {
        store: Mutex::new(Some(original.store().unwrap())),
        store_id: original.store_id,
        failed: tokio::sync::watch::channel(false).0,
        config: ServiceConfig {
            process_ownership: original.config.process_ownership.clone(),
            service_key: Arc::clone(&original.config.service_key),
            endpoint_key: Arc::clone(&original.config.endpoint_key),
            clock,
            region: original.config.region.clone(),
            relays: original.config.relays.clone(),
            relay_hint: original.config.relay_hint.clone(),
            push_enabled: false,
            stats_enabled: false,
            stats_geoip: None,
            allowed_accounts: original.config.allowed_accounts.clone(),
        },
        work: WorkPolicy::default(),
        description: Mutex::new(original.description.lock().unwrap().clone()),
        pools: Arc::new(WorkPools::new(Default::default())),
        limits: Default::default(),
        signals: Default::default(),
        stats: Arc::new(crate::mailbox::MailboxStats::new(None, false)),
        frozen: AtomicBool::new(false),
        maintenance: Mutex::new(MaintenanceCursor::default()),
        execution_hook: Mutex::new(None),
        preparation_hook: Mutex::new(None),
    })
}

#[tokio::test(start_paused = true)]
async fn failed_clock_with_pending_hints_never_spins_and_retries_after_one_second() {
    backoff(false).await;
}
#[tokio::test(start_paused = true)]
async fn an_idle_turn_without_hints_backs_off() {
    backoff(true).await;
}

#[tokio::test(start_paused = true)]
async fn pending_work_crosses_empty_phases_then_idle_backs_off() {
    let f = Fixture::new(46).await;
    let sample = f.clock;
    let shared = shared(&f, Arc::new(move || Some(sample)));
    shared.maintenance.lock().unwrap().hint(f.roster.allocation);
    for _ in 0..3 {
        assert_eq!(
            scheduler::maintain(&shared).await,
            tokio::time::Instant::now()
        );
    }
    assert_eq!(
        scheduler::maintain(&shared).await - tokio::time::Instant::now(),
        std::time::Duration::from_secs(1)
    );
    f.close().await;
}
async fn backoff(healthy: bool) {
    let f = Fixture::new(47).await;
    let count = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&count);
    let sample = f.clock;
    let shared = shared(
        &f,
        Arc::new(move || {
            observed.fetch_add(1, Ordering::SeqCst);
            healthy.then_some(sample)
        }),
    );
    if !healthy {
        shared.maintenance.lock().unwrap().hint(f.roster.allocation);
    }
    let deadline = scheduler::maintain(&shared).await;
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(
        deadline - tokio::time::Instant::now(),
        std::time::Duration::from_secs(1)
    );
    let mut sleep = Box::pin(tokio::time::sleep_until(deadline));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(999), &mut sleep)
            .await
            .is_err()
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);
    sleep.await;
    let deadline = scheduler::maintain(&shared).await;
    assert_eq!(count.load(Ordering::SeqCst), 2);
    assert_eq!(
        deadline - tokio::time::Instant::now(),
        std::time::Duration::from_secs(1)
    );
    f.close().await;
}

#[tokio::test]
async fn a_maintenance_cursor_held_across_io_cannot_block_read_completion_hints() {
    let f = Fixture::new(48).await;
    let sample = f.clock;
    let shared = shared(&f, Arc::new(move || Some(sample)));
    let held = shared.maintenance.lock().unwrap();
    let worker = Arc::clone(&shared);
    let allocation = f.roster.allocation;
    let (done, answer) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        worker.hint_result(FrameKind::AUTH, Some(allocation), &Ok::<_, StoreError>(()));
        let _ = done.send(worker.maintenance_pending());
    });
    let immediate = answer.recv_timeout(std::time::Duration::from_millis(200));
    drop(held);
    thread.join().unwrap();
    f.close().await;
    assert!(!immediate.unwrap());
}
