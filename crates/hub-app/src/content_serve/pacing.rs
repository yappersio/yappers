//! Shared upload pacing for bytes the provider has already written.

use tokio::{
    sync::{Mutex, Notify},
    time::{Duration, Instant},
};

const NANOS_PER_SECOND: u128 = 1_000_000_000;

pub(super) struct BandwidthPacer {
    state: Mutex<State>,
    pub(super) changed: Notify,
}

struct State {
    at: Instant,
    rate: u64,
    revision: u64,
    charged: u128,
    paid: u128,
}

#[derive(Clone, Copy)]
pub(super) struct Reservation(u128);

impl BandwidthPacer {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(State {
                at: Instant::now(),
                rate: 0,
                revision: 0,
                charged: 0,
                paid: 0,
            }),
            changed: Notify::new(),
        }
    }

    pub(super) async fn reserve(&self, bytes: u64) -> Option<Reservation> {
        let mut state = self.state.lock().await;
        state.advance(Instant::now());
        state.charged = state
            .charged
            .checked_add(u128::from(bytes) * NANOS_PER_SECOND)?;
        let reservation = Reservation(state.charged);
        Some(reservation)
    }

    pub(super) async fn configure(&self, revision: u64, rate: u64) {
        let mut state = self.state.lock().await;
        let changed = state.update(Instant::now(), revision, rate);
        drop(state);
        if changed {
            self.changed.notify_waiters();
        }
    }

    pub(super) async fn deadline(&self, reservation: Reservation) -> Option<Instant> {
        let mut state = self.state.lock().await;
        let now = Instant::now();
        state.advance(now);
        if state.rate == 0 {
            return None;
        }
        let remaining = reservation.0.saturating_sub(state.paid);
        let delay = remaining.div_ceil(u128::from(state.rate));
        let delay = Duration::from_nanos(u64::try_from(delay).ok()?);
        now.checked_add(delay)
    }

    #[cfg(test)]
    pub(super) async fn charged_bytes(&self) -> u128 {
        self.state.lock().await.charged / NANOS_PER_SECOND
    }

    #[cfg(test)]
    pub(super) async fn observed_rate(&self) -> u64 {
        self.state.lock().await.rate
    }
}

impl State {
    fn advance(&mut self, now: Instant) {
        let credit = now
            .duration_since(self.at)
            .as_nanos()
            .saturating_mul(u128::from(self.rate));
        self.paid = self.paid.saturating_add(credit).min(self.charged);
        self.at = now;
    }

    fn update(&mut self, now: Instant, revision: u64, rate: u64) -> bool {
        self.advance(now);
        if revision < self.revision {
            return false;
        }
        let changed = self.revision != revision || self.rate != rate;
        self.revision = revision;
        self.rate = rate;
        changed
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn pacer_deadline_uses_time_after_contended_lock() {
        let pacer = Arc::new(BandwidthPacer::new());
        let started = Instant::now();
        pacer.configure(1, 100).await;
        let reservation = pacer.reserve(100).await.unwrap();
        let mut state = pacer.state.lock().await;
        let worker_pacer = Arc::clone(&pacer);
        let worker = tokio::spawn(async move { worker_pacer.deadline(reservation).await });
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(200)).await;
        state.advance(Instant::now());
        drop(state);
        assert_eq!(
            worker.await.unwrap(),
            Some(started + Duration::from_secs(1))
        );
        tokio::time::advance(Duration::from_millis(100)).await;
        assert_eq!(
            pacer.deadline(reservation).await,
            Some(started + Duration::from_secs(1))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn pacer_does_not_apply_an_older_policy_revision() {
        let pacer = BandwidthPacer::new();
        let started = Instant::now();
        pacer.configure(2, 10).await;
        let reservation = pacer.reserve(100).await.unwrap();
        pacer.configure(1, 1_000).await;
        assert_eq!(pacer.observed_rate().await, 10);
        assert_eq!(
            pacer.deadline(reservation).await,
            Some(started + Duration::from_secs(10))
        );
    }
}
