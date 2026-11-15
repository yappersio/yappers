//! The real hosted worker, with a finite claim queue and a recording fake gateway.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::push::gateway::{BatchError, WakeSink};
use hub_core::{
    bounded::BoundedBytes,
    push::{
        PushGatewayKeyId, PushWake, PushWakeClass, PushWakeResult,
        SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES, SealedPushRegistration,
    },
    wire::WireVersion,
};
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{sync::Notify, time::Instant};

struct FakeGateway {
    seen: Mutex<Vec<PushWake>>,
    calls: AtomicUsize,
    done: Notify,
}
impl WakeSink for FakeGateway {
    async fn send(&self, wakes: Vec<PushWake>) -> Result<Vec<PushWakeResult>, BatchError> {
        assert!(!wakes.is_empty() && wakes.len() <= hub_core::push::MAX_PUSH_WAKES_PER_BATCH);
        self.calls.fetch_add(1, Ordering::SeqCst);
        // Healthy provider latency, rather than free instantaneous responses.
        tokio::time::sleep(Duration::from_millis(10)).await;
        let results = vec![PushWakeResult::SENT; wakes.len()];
        let mut seen = self.seen.lock().unwrap();
        seen.extend(wakes);
        if seen.len() == 10_000 {
            self.done.notify_one();
        }
        Ok(results)
    }
}

#[tokio::test(start_paused = true)]
async fn ten_thousand_wakes_reach_the_fake_gateway_before_the_original_deadline() {
    let began = Instant::now();
    let deadline = began + Duration::from_secs(120);
    let queue = Arc::new(Mutex::new(
        (0..10_000_u64)
            .map(|id| {
                let mut enc = [0; 32];
                enc[..8].copy_from_slice(&id.to_be_bytes());
                (
                    deadline,
                    PushWake {
                        class: PushWakeClass::MESSAGE,
                        registration: SealedPushRegistration {
                            version: WireVersion::new(),
                            gateway_key_id: PushGatewayKeyId([4; 8]),
                            hpke_enc: enc,
                            ciphertext: BoundedBytes::new(vec![
                                6;
                                SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES
                            ])
                            .unwrap(),
                            ext: Default::default(),
                        },
                    },
                )
            })
            .collect::<VecDeque<_>>(),
    ));
    let gateway = Arc::new(FakeGateway {
        seen: Mutex::new(Vec::new()),
        calls: AtomicUsize::new(0),
        done: Notify::new(),
    });
    let expired = Arc::new(AtomicUsize::new(0));
    let (stop, cancel) = watch::channel(false);
    let worker_queue = Arc::clone(&queue);
    let worker_gateway = Arc::clone(&gateway);
    let worker_expired = Arc::clone(&expired);
    let task = tokio::spawn(async move {
        run_push(
            || {
                let queue = Arc::clone(&worker_queue);
                let gateway = Arc::clone(&worker_gateway);
                let expired = Arc::clone(&worker_expired);
                async move {
                    // Model the store's immutable deadline and 64-claim contract.
                    // The store/adapter tests separately exercise durable claims,
                    // per-recipient budgets, retries and exact completion fences.
                    let wakes = {
                        let mut queue = queue.lock().unwrap();
                        let mut wakes = Vec::new();
                        for _ in 0..128 {
                            if wakes.len() == hub_core::push::MAX_PUSH_WAKES_PER_BATCH {
                                break;
                            }
                            let Some((deadline, wake)) = queue.pop_front() else {
                                break;
                            };
                            if Instant::now() >= deadline {
                                expired.fetch_add(1, Ordering::SeqCst);
                            } else {
                                wakes.push(wake);
                            }
                        }
                        wakes
                    };
                    let attempted = wakes.len();
                    if attempted > 0 {
                        gateway.send(wakes).await.unwrap();
                    }
                    Ok(PushDispatchTurn {
                        attempted,
                        retry_after: None,
                    })
                }
            },
            cancel,
        )
        .await;
    });
    tokio::time::timeout(Duration::from_secs(30), gateway.done.notified())
        .await
        .unwrap();
    stop.send(true).unwrap();
    task.await.unwrap();
    let elapsed = began.elapsed();
    assert!(elapsed < Duration::from_secs(5), "burst took {elapsed:?}");
    assert_eq!(expired.load(Ordering::SeqCst), 0);
    assert!(queue.lock().unwrap().is_empty());
    let seen = gateway.seen.lock().unwrap();
    assert_eq!(seen.len(), 10_000);
    assert_eq!(
        seen.iter()
            .map(|w| w.registration.hpke_enc)
            .collect::<HashSet<_>>()
            .len(),
        10_000
    );
    assert_eq!(gateway.calls.load(Ordering::SeqCst), 157);
    eprintln!(
        "LIMIT-14: 10000 wakes in 157 bounded batches, {:.3}s virtual gateway time, {:.0} wakes/s",
        elapsed.as_secs_f64(),
        10_000.0 / elapsed.as_secs_f64()
    );
}

#[tokio::test(start_paused = true)]
async fn an_idle_push_queue_waits_a_second() {
    let calls = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(Notify::new());
    let (stop, cancel) = watch::channel(false);
    let observed = Arc::clone(&calls);
    let signal = Arc::clone(&entered);
    let task = tokio::spawn(run_push(
        move || {
            observed.fetch_add(1, Ordering::SeqCst);
            signal.notify_one();
            std::future::ready(Ok(PushDispatchTurn {
                attempted: 0,
                retry_after: None,
            }))
        },
        cancel,
    ));
    entered.notified().await;
    tokio::time::advance(Duration::from_millis(999)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    tokio::time::advance(Duration::from_millis(1)).await;
    entered.notified().await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    stop.send(true).unwrap();
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_full_rate_limited_batch_does_not_burst_into_the_next_recipients() {
    let calls = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(Notify::new());
    let (stop, cancel) = watch::channel(false);
    let observed = Arc::clone(&calls);
    let signal = Arc::clone(&entered);
    let task = tokio::spawn(run_push(
        move || {
            observed.fetch_add(1, Ordering::SeqCst);
            signal.notify_one();
            std::future::ready(Ok(PushDispatchTurn {
                attempted: 64,
                retry_after: Some(Duration::from_secs(2)),
            }))
        },
        cancel,
    ));
    entered.notified().await;
    tokio::time::advance(Duration::from_millis(1_999)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    tokio::time::advance(Duration::from_millis(1)).await;
    entered.notified().await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    stop.send(true).unwrap();
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn prompt_batches_yield_to_cancellation() {
    let calls = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(Notify::new());
    let (stop, cancel) = watch::channel(false);
    let observed = Arc::clone(&calls);
    let signal = Arc::clone(&entered);
    let task = tokio::spawn(run_push(
        move || {
            let count = observed.fetch_add(1, Ordering::SeqCst);
            signal.notify_one();
            std::future::ready(Ok(PushDispatchTurn {
                attempted: if count < 1_000 { 64 } else { 0 },
                retry_after: None,
            }))
        },
        cancel,
    ));
    entered.notified().await;
    stop.send(true).unwrap();
    task.await.unwrap();
    assert!(
        calls.load(Ordering::SeqCst) < 8,
        "full batches starved the stop task"
    );
}

#[tokio::test(start_paused = true)]
async fn an_in_flight_gateway_can_be_cancelled() {
    let entered = Arc::new(Notify::new());
    let signal = Arc::clone(&entered);
    let (stop, cancel) = watch::channel(false);
    let task = tokio::spawn(run_push(
        move || {
            signal.notify_one();
            std::future::pending::<Result<PushDispatchTurn, PushAdapterError>>()
        },
        cancel,
    ));
    entered.notified().await;
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_millis(1), task)
        .await
        .unwrap()
        .unwrap();
}
