//! Report A (2026-11-12): the peer devices a dial just failed to reach. A friend with one
//! offline device (a closed laptop) made every message dial it again and wait out its connect
//! timeout. A device noted here is not dialed until its short, growing wait ends; its share of
//! each message goes to the mailbox copy the attempt leaves for devices without a receipt. The
//! device reaching this one, or answering a dial, ends its wait at once. Memory only, keyed by
//! the device's endpoint id, in the style of the retry runtime's per-peer direct backoff.
use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use tokio::time::Instant;

/// The first wait after a failed dial, doubled per failure since the device last answered.
const UNREACHABLE_FIRST: Duration = Duration::from_secs(10);
/// The longest wait: a device that comes back is dialed again within it at the latest.
const UNREACHABLE_CAP: Duration = Duration::from_secs(2 * 60);
/// How many failed dials in a row keep the first wait, so a device that just came online is
/// reached within about a minute.
pub(crate) const DIRECT_RETRY_FLAT_ATTEMPTS: u32 = 6;

#[derive(Clone, Copy, Debug)]
struct Unreachable {
    failures: u32,
    until: Instant,
}

/// The devices whose last dial failed, by endpoint id.
#[derive(Default)]
pub(crate) struct UnreachableDevices {
    devices: Mutex<BTreeMap<[u8; 32], Unreachable>>,
}

impl UnreachableDevices {
    fn devices(&self) -> std::sync::MutexGuard<'_, BTreeMap<[u8; 32], Unreachable>> {
        self.devices.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A dial to `endpoint` reached no device: it waits before the next one. An entry whose wait
    /// ended a cap ago goes, so the book holds only devices that failed lately.
    pub(crate) fn note_unreachable(&self, endpoint: [u8; 32]) {
        let now = Instant::now();
        let mut devices = self.devices();
        devices.retain(|_, entry| now < entry.until + UNREACHABLE_CAP);
        let failures = devices
            .get(&endpoint)
            .map_or(1, |entry| entry.failures.saturating_add(1));
        let wait = crate::backoff::jittered(
            UNREACHABLE_FIRST,
            UNREACHABLE_CAP,
            failures
                .saturating_sub(DIRECT_RETRY_FLAT_ATTEMPTS - 1)
                .max(1),
        );
        devices.insert(
            endpoint,
            Unreachable {
                failures,
                until: now + wait,
            },
        );
    }

    /// `endpoint` answered or reached this device: it is dialed again at once.
    pub(crate) fn note_reachable(&self, endpoint: &[u8; 32]) {
        self.devices().remove(endpoint);
    }

    /// This device's own network changed: every device may be reachable again.
    pub(crate) fn clear(&self) {
        self.devices().clear();
    }

    /// Whether `endpoint` still waits after a failed dial.
    pub(crate) fn is_waiting(&self, endpoint: &[u8; 32]) -> bool {
        self.devices()
            .get(endpoint)
            .is_some_and(|entry| Instant::now() < entry.until)
    }

    /// `candidates` without the devices that still wait, unless every one does: then the peer
    /// itself looks unreachable, which the retry runtime's per-peer backoff already handles.
    pub(crate) fn dialable(
        &self,
        candidates: Vec<hub_net::IrohEndpointAddr>,
    ) -> Vec<hub_net::IrohEndpointAddr> {
        let (waiting, dialable): (Vec<_>, Vec<_>) = candidates
            .into_iter()
            .partition(|candidate| self.is_waiting(candidate.id.as_bytes()));
        if dialable.is_empty() {
            return waiting;
        }
        if !waiting.is_empty() {
            tracing::debug!(
                skipped = waiting.len(),
                "delivery retry: devices that just failed a dial wait for the mailbox copy"
            );
        }
        dialable
    }
}

impl crate::HubApp {
    /// A peer device reached this one directly: a delivery to it dials it again at once.
    pub(crate) fn note_device_reached(&self, endpoint: hub_core::ids::IrohEndpointId) {
        self.unreachable_devices.note_reachable(endpoint.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_failed_device_waits_with_a_growing_bound_and_an_answer_ends_it() {
        let book = UnreachableDevices::default();
        let device = [7; 32];
        assert!(!book.is_waiting(&device));
        book.note_unreachable(device);
        assert!(book.is_waiting(&device));
        tokio::time::advance(UNREACHABLE_FIRST).await;
        assert!(
            !book.is_waiting(&device),
            "the first wait is at most the first bound"
        );
        book.note_unreachable(device);
        tokio::time::advance(UNREACHABLE_FIRST / 2 - Duration::from_millis(1)).await;
        assert!(
            book.is_waiting(&device),
            "the first six waits keep the first bound"
        );
        tokio::time::advance(UNREACHABLE_FIRST).await;
        assert!(!book.is_waiting(&device));
        book.note_reachable(&device);
        assert!(!book.is_waiting(&device));
        book.note_unreachable(device);
        book.clear();
        assert!(!book.is_waiting(&device));
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_six_failed_dials_keep_the_first_device_wait() {
        let book = UnreachableDevices::default();
        let device = [9; 32];
        for _ in 1..=DIRECT_RETRY_FLAT_ATTEMPTS {
            book.note_unreachable(device);
            let until = book
                .devices()
                .get(&device)
                .map(|entry| entry.until)
                .unwrap();
            let wait = until - tokio::time::Instant::now();
            assert!(wait >= UNREACHABLE_FIRST / 2 && wait <= UNREACHABLE_FIRST);
        }
        book.note_unreachable(device);
        let wait = book
            .devices()
            .get(&device)
            .map(|entry| entry.until)
            .unwrap()
            - tokio::time::Instant::now();
        assert!(wait >= UNREACHABLE_FIRST && wait <= UNREACHABLE_FIRST * 2);
    }
}
