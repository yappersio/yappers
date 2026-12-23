//! Keeps the copies within the cache limits as they arrive, Telegram-like
//! (decision 2026-10-24), not only at startup and on a settings save.
//!
//! Each installed file calls [`note_copy_arrived`]. That costs one lock and
//! no store read: this module keeps an upper bound of what the copies come
//! to -- what the last [`super::enforce_content_custody`] pass left, plus
//! every arrival since -- next to the limits that pass applied. Only an
//! arrival that takes the bound over a limit schedules a pass, and at most
//! one pass runs per [`ARRIVAL_PASS_DELAY`]: arrivals while one waits join
//! it. The pass is the ordinary one, so it runs off the operations lock
//! (review R4-A-01) on the store worker.
//!
//! The bound only overcounts: a release anywhere else lowers what the copies
//! hold, an own upload or a copy fetched again counts as one more. A policy
//! change forgets it, and so does a failed pass, so the next arrival
//! schedules a pass.

use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use hub_store::ContentResourcePolicy;

use crate::HubApp;

/// The least time between an arrival and the pass it schedules, and so
/// between two arrival passes.
pub(crate) const ARRIVAL_PASS_DELAY: Duration = Duration::from_secs(30);

/// A scheduled pass that has not begun this long after it was scheduled is taken as lost (its
/// task was dropped with a runtime): the next arrival schedules a new one (never-brick NET-7).
const LOST_PASS_AFTER: Duration = Duration::from_secs(4 * 30);

/// See the module doc. One per [`HubApp`].
#[derive(Default)]
pub(crate) struct CustodyArrivals {
    state: Mutex<ArrivalState>,
    #[cfg(test)]
    pub(super) passes: PassCounter,
}

#[derive(Default)]
struct ArrivalState {
    /// The copies' bytes and count after the last pass plus every arrival
    /// since, and the limits that pass applied. `None` until a pass settles.
    estimate: Option<Estimate>,
    /// Arrivals since the running pass began reading the copies: they may be
    /// missing from what it reads.
    since_scan: (u64, u64),
    /// When the waiting pass was scheduled; `None` once it began.
    scheduled_at: Option<Instant>,
}

impl ArrivalState {
    /// Whether a scheduled pass is still to begin. One whose task never ran is forgotten after
    /// [`LOST_PASS_AFTER`], so a dropped task never stops the passes for good.
    fn pass_waiting(&self, now: Instant) -> bool {
        self.scheduled_at
            .is_some_and(|at| now.saturating_duration_since(at) < LOST_PASS_AFTER)
    }
}

#[derive(Clone, Copy)]
struct Estimate {
    bytes: u64,
    count: u64,
    max_disk_bytes: u64,
    max_content_count: u64,
}

impl Estimate {
    fn within_limits(self) -> bool {
        self.bytes <= self.max_disk_bytes && self.count <= self.max_content_count
    }
}

impl CustodyArrivals {
    fn state(&self) -> std::sync::MutexGuard<'_, ArrivalState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A pass holding the physical blob operation begins reading the copies.
    pub(super) fn begin_scan(&self) {
        self.state().since_scan = (0, 0);
    }

    /// A pass left `bytes` in `count` copies under `policy`.
    pub(super) fn settle(&self, bytes: u64, count: u64, policy: ContentResourcePolicy) {
        let mut state = self.state();
        let (since_bytes, since_count) = state.since_scan;
        state.estimate = Some(Estimate {
            bytes: bytes.saturating_add(since_bytes),
            count: count.saturating_add(since_count),
            max_disk_bytes: policy.max_disk_bytes,
            max_content_count: u64::from(policy.max_content_count),
        });
    }

    /// The limits changed, or a pass failed: the next arrival schedules a pass.
    pub(super) fn forget(&self) {
        self.state().estimate = None;
    }
}

/// A file of `bytes` was installed on this device. Schedules a pass when the
/// copies may now be over a limit; see the module doc.
pub(crate) fn note_copy_arrived(app: &Arc<HubApp>, bytes: u64) {
    let arrivals = &app.content_custody_arrivals;
    {
        let mut state = arrivals.state();
        state.since_scan.0 = state.since_scan.0.saturating_add(bytes);
        state.since_scan.1 = state.since_scan.1.saturating_add(1);
        if let Some(estimate) = &mut state.estimate {
            estimate.bytes = estimate.bytes.saturating_add(bytes);
            estimate.count = estimate.count.saturating_add(1);
        }
        let now = Instant::now();
        if state.pass_waiting(now) || state.estimate.is_some_and(Estimate::within_limits) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        state.scheduled_at = Some(now);
        runtime.spawn(arrival_pass(Arc::downgrade(app)));
    }
}

async fn arrival_pass(app: Weak<HubApp>) {
    tokio::time::sleep(ARRIVAL_PASS_DELAY).await;
    let Some(app) = app.upgrade() else {
        return;
    };
    // Arrivals from now on schedule the next pass, at least a delay away.
    app.content_custody_arrivals.state().scheduled_at = None;
    if let Ok(now_ms) = hub_core::time::unix_now_ms()
        && let Err(error) = super::enforce_content_custody(&app, now_ms).await
    {
        tracing::debug!(?error, "content custody: an arrival pass failed");
    }
    #[cfg(test)]
    app.content_custody_arrivals
        .passes
        .send_modify(|passes| *passes += 1);
}

#[cfg(test)]
pub(super) type PassCounter = tokio::sync::watch::Sender<u32>;

#[cfg(test)]
mod tests {
    use super::*;

    /// NET-7 (never-brick): a pass whose task was dropped before it ran must not keep every
    /// later arrival from scheduling one.
    #[test]
    fn a_lost_pass_stops_counting_as_waiting() {
        let now = Instant::now();
        let mut state = ArrivalState {
            scheduled_at: Some(now),
            ..ArrivalState::default()
        };
        assert!(state.pass_waiting(now + ARRIVAL_PASS_DELAY));
        assert!(!state.pass_waiting(now + LOST_PASS_AFTER));
        state.scheduled_at = None;
        assert!(!state.pass_waiting(now));
        assert!(LOST_PASS_AFTER > ARRIVAL_PASS_DELAY);
    }
}
