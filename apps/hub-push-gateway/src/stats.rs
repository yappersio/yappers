//! Aggregate push counters and salted unique-registration sketches.
//!
//! The gateway sees a device token only long enough to open its sealed
//! registration and to add its bytes to an in-memory salted HyperLogLog. No
//! token, registration, mailbox endpoint or account is stored in this module.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::push::{PushPlatform, PushWakeClass, PushWakeResult};
use hub_ops_stats::{CounterKind, CounterSample, StatsSnapshot, UniqueSeries, UniqueSnapshot};
use tokio::sync::mpsc;

/// Content-free push aggregates shared by the request path and stats listener.
pub struct PushStats {
    started_at_ms: i64,
    apns_message: AtomicU64,
    apns_call: AtomicU64,
    fcm_message: AtomicU64,
    fcm_call: AtomicU64,
    other_message: AtomicU64,
    other_call: AtomicU64,
    sent: AtomicU64,
    gone: AtomicU64,
    retry: AtomicU64,
    rate_limited: AtomicU64,
    rejected: AtomicU64,
    coalesced: AtomicU64,
    unique_registrations: Arc<UniqueSeries>,
    token_tx: Option<mpsc::Sender<Vec<u8>>>,
    token_rx: Mutex<Option<mpsc::Receiver<Vec<u8>>>>,
    #[cfg(test)]
    unique_enqueued: AtomicU64,
}

impl PushStats {
    /// Creates counters; registration hashing starts only with the stats listener.
    #[must_use]
    pub fn new(enabled: bool) -> Self {
        let (token_tx, token_rx) = if enabled {
            let (tx, rx) = mpsc::channel(4_096);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        Self {
            started_at_ms: now_ms(),
            apns_message: AtomicU64::new(0),
            apns_call: AtomicU64::new(0),
            fcm_message: AtomicU64::new(0),
            fcm_call: AtomicU64::new(0),
            other_message: AtomicU64::new(0),
            other_call: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            gone: AtomicU64::new(0),
            retry: AtomicU64::new(0),
            rate_limited: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
            coalesced: AtomicU64::new(0),
            unique_registrations: Arc::new(UniqueSeries::new("push.unique.registrations")),
            token_tx,
            token_rx: Mutex::new(token_rx),
            #[cfg(test)]
            unique_enqueued: AtomicU64::new(0),
        }
    }

    /// Starts the off-request-path unique worker and period timer.
    pub fn start_worker(self: &Arc<Self>) {
        let receiver = self
            .token_rx
            .lock()
            .ok()
            .and_then(|mut receiver| receiver.take());
        let Some(mut receiver) = receiver else {
            return;
        };
        let unique = Arc::clone(&self.unique_registrations);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            loop {
                tokio::select! {
                    Some(token) = receiver.recv() => {
                        unique.observe(now_ms(), &token);
                    }
                    _ = tick.tick() => {
                        unique.rotate(now_ms());
                    }
                }
            }
        });
    }

    /// Counts one attempted wake; the unique token goes to the worker queue.
    pub fn wake(&self, platform: PushPlatform, class: PushWakeClass, token: &[u8]) {
        let message = class != PushWakeClass::CALL;
        let counter = match (platform, message) {
            (PushPlatform::APNS, true) => &self.apns_message,
            (PushPlatform::APNS, false) => &self.apns_call,
            (PushPlatform::FCM, true) => &self.fcm_message,
            (PushPlatform::FCM, false) => &self.fcm_call,
            (_, true) => &self.other_message,
            (_, false) => &self.other_call,
        };
        counter.fetch_add(1, Ordering::Relaxed);
        let Some(sender) = &self.token_tx else {
            return;
        };
        if sender.try_send(token.to_vec()).is_ok() {
            #[cfg(test)]
            self.unique_enqueued.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Counts a token-rate refusal that asks the mailbox to coalesce and retry.
    pub fn coalesced(&self) {
        self.coalesced.fetch_add(1, Ordering::Relaxed);
    }

    /// Counts one provider answer by its bounded class.
    pub fn provider_result(&self, result: PushWakeResult) {
        match result {
            PushWakeResult::SENT => {
                self.sent.fetch_add(1, Ordering::Relaxed);
            }
            PushWakeResult::GONE => {
                self.gone.fetch_add(1, Ordering::Relaxed);
            }
            PushWakeResult::RETRY => {
                self.retry.fetch_add(1, Ordering::Relaxed);
            }
            PushWakeResult::RATE_LIMITED => {
                self.rate_limited.fetch_add(1, Ordering::Relaxed);
            }
            PushWakeResult::REJECTED => {
                self.rejected.fetch_add(1, Ordering::Relaxed);
            }
            _ => {
                self.rejected.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Builds the loopback stats body.
    #[must_use]
    pub fn snapshot(&self) -> StatsSnapshot {
        let now = now_ms();
        let mut snapshot = StatsSnapshot::new("push-gateway", now);
        snapshot.process_start_ms = self.started_at_ms;
        snapshot.counters = vec![
            counter("push.wake.requests.apns.message", &self.apns_message),
            counter("push.wake.requests.apns.call", &self.apns_call),
            counter("push.wake.requests.fcm.message", &self.fcm_message),
            counter("push.wake.requests.fcm.call", &self.fcm_call),
            counter("push.wake.requests.other.message", &self.other_message),
            counter("push.wake.requests.other.call", &self.other_call),
            counter("push.provider.sent", &self.sent),
            counter("push.provider.gone", &self.gone),
            counter("push.provider.retry", &self.retry),
            counter("push.provider.rate_limited", &self.rate_limited),
            counter("push.provider.rejected", &self.rejected),
            counter("push.retries", &self.retry),
            counter("push.coalesced", &self.coalesced),
        ];
        snapshot.unique = self.unique(now);
        snapshot
    }

    /// Finalized and live unique-registration estimates.
    #[must_use]
    pub fn unique(&self, now_ms: i64) -> UniqueSnapshot {
        self.unique_registrations.snapshot(now_ms)
    }

    /// Whether the loopback listener enabled unique observations.
    #[cfg(test)]
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.token_tx.is_some()
    }
}

fn counter(name: &str, value: &AtomicU64) -> CounterSample {
    CounterSample::new(
        name,
        "wakes",
        CounterKind::Counter,
        value.load(Ordering::Relaxed),
    )
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn wakes_split_by_platform_and_class_and_results_by_reason() {
        let stats = PushStats::new(true);
        stats.wake(PushPlatform::APNS, PushWakeClass::MESSAGE, b"token-a");
        stats.wake(PushPlatform::APNS, PushWakeClass::CALL, b"token-b");
        stats.wake(PushPlatform::FCM, PushWakeClass::MESSAGE, b"token-a");
        stats.provider_result(PushWakeResult::SENT);
        stats.provider_result(PushWakeResult::GONE);
        stats.provider_result(PushWakeResult::RETRY);
        stats.provider_result(PushWakeResult::RATE_LIMITED);
        stats.provider_result(PushWakeResult::REJECTED);
        stats.coalesced();
        let snapshot = stats.snapshot();
        let value = |name: &str| {
            snapshot
                .counters
                .iter()
                .find(|counter| counter.name == name)
                .map(|counter| counter.value)
                .unwrap()
        };
        assert_eq!(value("push.wake.requests.apns.message"), 1);
        assert_eq!(value("push.wake.requests.apns.call"), 1);
        assert_eq!(value("push.wake.requests.fcm.message"), 1);
        assert_eq!(value("push.provider.sent"), 1);
        assert_eq!(value("push.provider.gone"), 1);
        assert_eq!(value("push.provider.retry"), 1);
        assert_eq!(value("push.provider.rate_limited"), 1);
        assert_eq!(value("push.provider.rejected"), 1);
        assert_eq!(value("push.coalesced"), 1);
        assert!(!snapshot.unique.current.is_empty());
    }

    #[test]
    fn disabled_stats_do_not_hash_or_queue_registrations() {
        let stats = PushStats::new(false);
        stats.wake(PushPlatform::APNS, PushWakeClass::MESSAGE, b"token-a");
        assert!(!stats.is_enabled());
        assert!(stats.token_tx.is_none());
        assert_eq!(stats.unique_enqueued.load(Ordering::Relaxed), 0);
    }
}
