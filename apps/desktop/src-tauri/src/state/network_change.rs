//! Code review L2: a changed network on Android, told to every endpoint this app runs.
//!
//! netwatch's Android monitor sees no route change, so iroh keeps the interface list it read
//! at bind: after a move from one Wi-Fi to another the old LAN address stays a direct
//! candidate, signed into the device route and the Space endpoint hints, and the new one is
//! missing until the endpoint is told (`iroh::Endpoint::network_change`). That also runs
//! iroh's full network-change path: its transports are checked and its paths re-examined.
//! `AndroidNetworkMonitor.kt` reports each change of the default network or of its addresses
//! straight to Rust (`android_network`), never through the webview, which is paused in the
//! background.
//!
//! Desktop connectivity restoration and mobile resume use the same generation guard.
//!
//! ## Android callback burst rules
//!
//! - A switch of networks arrives as several callbacks. One burst tells the endpoints once,
//!   `QUIET` after its last callback and at most `MAX_DELAY` after its first, so a network
//!   that keeps changing is still told.
//! - A burst carries the newest network generation its callbacks saw. The account endpoint is
//!   told only while that generation still runs: a network started since bound after the
//!   change and read the new interfaces itself, and the endpoint of an account switched to
//!   since is never told of a change from before it ran. The embedded mailbox is told
//!   whichever service runs at the time; a replaced one is never reached.

use std::sync::atomic::Ordering;

#[cfg(any(target_os = "android", test))]
use std::time::Duration;
#[cfg(any(target_os = "android", test))]
use tokio::time::Instant;

use super::DesktopState;

/// How long a burst waits after its last callback.
#[cfg(any(target_os = "android", test))]
pub(crate) const QUIET: Duration = Duration::from_millis(1_500);
/// How long a burst waits after its first callback at most.
#[cfg(any(target_os = "android", test))]
pub(crate) const MAX_DELAY: Duration = Duration::from_secs(4);

#[cfg(any(target_os = "android", test))]
#[derive(Clone, Copy, Debug)]
struct Pending {
    first: Instant,
    last: Instant,
    generation: u64,
}

/// The callbacks not yet told (see the module doc). Pure: the caller feeds it the clock and
/// the network generation.
#[cfg(any(target_os = "android", test))]
#[derive(Debug)]
pub(crate) struct NetworkChangeBurst {
    pending: Option<Pending>,
}

#[cfg(any(target_os = "android", test))]
impl NetworkChangeBurst {
    pub(crate) const fn new() -> Self {
        Self { pending: None }
    }

    /// A callback at `now`, seen while the network of `generation` runs.
    pub(crate) fn signal(&mut self, now: Instant, generation: u64) {
        match &mut self.pending {
            Some(pending) => {
                pending.last = pending.last.max(now);
                pending.generation = pending.generation.max(generation);
            }
            None => {
                self.pending = Some(Pending {
                    first: now,
                    last: now,
                    generation,
                });
            }
        }
    }

    /// When the burst that waits is due, if one waits.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.pending
            .map(|pending| (pending.last + QUIET).min(pending.first + MAX_DELAY))
    }

    /// The generation of the burst due at `now`, which ends it; `None` while none is due.
    pub(crate) fn take_due(&mut self, now: Instant) -> Option<u64> {
        if self.deadline()? > now {
            return None;
        }
        self.pending.take().map(|pending| pending.generation)
    }
}

/// Which endpoints [`DesktopState::notify_network_change`] told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NetworkChangeTold {
    /// The account endpoint, running under the burst's generation.
    pub(crate) account: bool,
    /// The embedded mailbox's endpoint.
    pub(crate) mailbox: bool,
}

impl DesktopState {
    /// The network generation a callback is seen under.
    pub(crate) fn network_change_generation(&self) -> u64 {
        self.network_generation_value.load(Ordering::Acquire)
    }

    /// Tells the endpoints that run now of a burst seen under `generation` (see the module
    /// doc); nothing once shutdown began.
    pub(crate) async fn notify_network_change(&self, generation: u64) -> NetworkChangeTold {
        if self.shutting_down.load(Ordering::Acquire) {
            return NetworkChangeTold::default();
        }
        let account = {
            // Under the lock every start and stop binds or closes the endpoint with, so the
            // endpoint told is the one that runs.
            let network = self.network.lock().await;
            self.network_generation_is_current(generation) && network.network_change().await
        };
        let mailbox = match self.embedded_mailbox.lock().await.as_ref() {
            Some(mailbox) => {
                mailbox.network_change().await;
                true
            }
            None => false,
        };
        NetworkChangeTold { account, mailbox }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    #[test]
    fn a_burst_is_told_once_after_its_last_callback() {
        let start = Instant::now();
        let mut burst = NetworkChangeBurst::new();
        assert_eq!(burst.deadline(), None);
        assert_eq!(burst.take_due(start), None);
        burst.signal(start, 4);
        burst.signal(at(start, 400), 4);
        burst.signal(at(start, 700), 4);
        assert_eq!(burst.deadline(), Some(at(start, 700) + QUIET));
        assert_eq!(
            burst.take_due(at(start, 700) + QUIET - Duration::from_millis(1)),
            None
        );
        assert_eq!(burst.take_due(at(start, 700) + QUIET), Some(4));
        assert_eq!(burst.deadline(), None);
        assert_eq!(burst.take_due(at(start, 60_000)), None);
    }

    #[test]
    fn a_network_that_keeps_changing_is_told_by_the_max_delay() {
        let start = Instant::now();
        let mut burst = NetworkChangeBurst::new();
        for step in 0..20 {
            burst.signal(at(start, step * 500), 2);
        }
        assert_eq!(burst.deadline(), Some(start + MAX_DELAY));
        assert_eq!(burst.take_due(start + MAX_DELAY), Some(2));
    }

    #[test]
    fn a_callback_after_a_told_burst_starts_a_new_one() {
        let start = Instant::now();
        let mut burst = NetworkChangeBurst::new();
        burst.signal(start, 1);
        assert_eq!(burst.take_due(start + QUIET), Some(1));
        let later = at(start, 10_000);
        burst.signal(later, 1);
        assert_eq!(burst.deadline(), Some(later + QUIET));
        assert_eq!(burst.take_due(later), None);
        assert_eq!(burst.take_due(later + QUIET), Some(1));
    }

    #[test]
    fn a_burst_carries_the_newest_generation_its_callbacks_saw() {
        let start = Instant::now();
        let mut burst = NetworkChangeBurst::new();
        burst.signal(start, 7);
        burst.signal(at(start, 100), 8);
        // A callback that read the generation before the newer one took over.
        burst.signal(at(start, 200), 7);
        assert_eq!(burst.take_due(at(start, 200) + QUIET), Some(8));
    }

    #[tokio::test]
    async fn only_the_network_of_the_burst_generation_is_told() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open_embedded_with_options(
            Some(directory.path()),
            false,
            hub_net::EndpointMode::LocalOnly,
            None,
        )
        .await
        .unwrap();
        state.create_account().await.unwrap();
        let before_start = state.network_change_generation();
        state.start_network().await.unwrap();
        let running = state.network_change_generation();
        assert_ne!(before_start, running);

        let told = state.notify_network_change(running).await;
        assert!(told.account);
        assert!(told.mailbox);
        // A burst seen before this network started never reaches its endpoint.
        let told = state.notify_network_change(before_start).await;
        assert!(!told.account);
        assert!(told.mailbox);

        state.shutdown_network().await;
        assert_eq!(
            state
                .notify_network_change(state.network_change_generation())
                .await,
            NetworkChangeTold::default()
        );
    }
}
