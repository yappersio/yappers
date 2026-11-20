//! Multi-account Seeder (design `multiacct-seeder.md` section 3): the one budget every seeder
//! of this process shares.
//!
//! The owner allows any number of own accounts to seed, so their cost is bounded by what they
//! share, never by refusing one more:
//!
//! - [`SeederBudget::upload`]: [`SEEDER_UPLOAD_BYTES_PER_SECOND`] for every seeder's serving of
//!   other people's copies together, on top of each account's own contribution settings;
//! - [`SeederBudget::download`]: [`SEEDER_DOWNLOAD_BYTES_PER_SECOND`] for every seeder's mirror
//!   fetches together, on top of each account's own mirror rate;
//! - [`SeederBudget::session_permit`]: [`SEEDER_SESSIONS`] live Space sessions across every
//!   seeder; an inbound one past it is refused with the typed `BUSY`, an outbound one not dialed;
//! - [`SeederBudget::paused`]: while the device is on battery or a constrained network, while a
//!   call or voice session runs, and for [`SEEDER_START_QUIET`] after a seeder starts, no seeder
//!   serves others' copies or fetches for a mirror. Own uploads, DM files, inbound sessions and
//!   the DM/call ingress never pause.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    time::Instant,
};

use crate::{ContentResourceCondition, ContentResourceSignals};

/// The upload rate every seeder's serving of others' copies shares.
pub const SEEDER_UPLOAD_BYTES_PER_SECOND: u64 = 1024 * 1024;
/// The download rate every seeder's mirror fetches share.
pub const SEEDER_DOWNLOAD_BYTES_PER_SECOND: u64 = 2 * 1024 * 1024;
/// The live Space sessions every seeder shares, inbound and outbound.
pub const SEEDER_SESSIONS: usize = 32;
/// How long after a seeder starts every seeder stays paused, so starts are not a burst.
pub const SEEDER_START_QUIET: Duration = Duration::from_secs(30);
/// How often a paused waiter looks again.
const PAUSE_RECHECK: Duration = Duration::from_secs(1);

/// A byte rate several callers share: each [`Self::take`] waits its turn, so all of them
/// together stay within the rate (plus at most the one take in flight).
#[derive(Debug)]
pub struct SharedRate {
    bytes_per_second: u64,
    /// When the next take may start.
    next: Mutex<Instant>,
}

impl SharedRate {
    #[must_use]
    pub fn new(bytes_per_second: u64) -> Self {
        Self {
            bytes_per_second: bytes_per_second.max(1),
            next: Mutex::new(Instant::now()),
        }
    }

    /// The shared rate in bytes per second.
    #[must_use]
    pub const fn bytes_per_second(&self) -> u64 {
        self.bytes_per_second
    }

    /// Waits until `bytes` fit the shared rate, then returns: the caller sends them.
    pub async fn take(&self, bytes: u64) {
        let start = {
            let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
            let start = (*next).max(Instant::now());
            *next = start + hub_net::RelayBudget::cost(bytes, self.bytes_per_second);
            start
        };
        tokio::time::sleep_until(start).await;
    }
}

/// Why the seeders pause now, if at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SeederPause {
    /// Battery or a constrained network, from the device's content signals.
    pub constrained: bool,
    /// A call or voice session runs on this device.
    pub call: bool,
    /// A seeder started less than [`SEEDER_START_QUIET`] ago.
    pub starting: bool,
}

impl SeederPause {
    /// Whether any reason holds.
    #[must_use]
    pub const fn any(self) -> bool {
        self.constrained || self.call || self.starting
    }
}

/// The budget every seeder of this process shares (see the module doc). One `Arc` is made by
/// the host and handed to each seeder.
pub struct SeederBudget {
    upload: SharedRate,
    download: SharedRate,
    sessions: Arc<Semaphore>,
    signals: watch::Receiver<ContentResourceSignals>,
    call_active: Box<dyn Fn() -> bool + Send + Sync>,
    quiet_until: Mutex<Option<Instant>>,
}

impl std::fmt::Debug for SeederBudget {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SeederBudget")
            .field("upload", &self.upload)
            .field("download", &self.download)
            .field("sessions_free", &self.sessions.available_permits())
            .finish_non_exhaustive()
    }
}

impl SeederBudget {
    /// The production budget: the fixed rates and sessions, the device's content `signals`, and
    /// a call counted from the process relay budget's audio sessions.
    #[must_use]
    pub fn new(signals: watch::Receiver<ContentResourceSignals>) -> Self {
        Self::with_limits(
            signals,
            SEEDER_UPLOAD_BYTES_PER_SECOND,
            SEEDER_DOWNLOAD_BYTES_PER_SECOND,
            SEEDER_SESSIONS,
            Box::new(|| hub_net::RelayBudget::global().audio_session_active()),
        )
    }

    /// A budget with other limits and call probe, for tests.
    #[must_use]
    pub fn with_limits(
        signals: watch::Receiver<ContentResourceSignals>,
        upload_bytes_per_second: u64,
        download_bytes_per_second: u64,
        sessions: usize,
        call_active: Box<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        Self {
            upload: SharedRate::new(upload_bytes_per_second),
            download: SharedRate::new(download_bytes_per_second),
            sessions: Arc::new(Semaphore::new(sessions)),
            signals,
            call_active,
            quiet_until: Mutex::new(None),
        }
    }

    /// The shared upload rate of others' copies.
    #[must_use]
    pub const fn upload(&self) -> &SharedRate {
        &self.upload
    }

    /// The shared download rate of mirror fetches.
    #[must_use]
    pub const fn download(&self) -> &SharedRate {
        &self.download
    }

    /// One live Space session's permit, or `None` when every one is taken.
    #[must_use]
    pub fn session_permit(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.sessions).try_acquire_owned().ok()
    }

    /// A seeder started now: every seeder stays paused for [`SEEDER_START_QUIET`].
    pub fn note_start(&self) {
        let until = Instant::now() + SEEDER_START_QUIET;
        let mut quiet = self
            .quiet_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *quiet = Some(quiet.map_or(until, |earlier| earlier.max(until)));
    }

    /// Why the seeders pause now.
    #[must_use]
    pub fn paused(&self) -> SeederPause {
        let signals = *self.signals.borrow();
        let starting = self
            .quiet_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some_and(|until| Instant::now() < until);
        SeederPause {
            constrained: signals.network == ContentResourceCondition::Constrained
                || signals.battery == ContentResourceCondition::Constrained,
            call: (self.call_active)(),
            starting,
        }
    }

    /// Returns once no pause reason holds.
    pub async fn wait_unpaused(&self) {
        while self.paused().any() {
            tokio::time::sleep(PAUSE_RECHECK).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    fn signals(condition: ContentResourceCondition) -> ContentResourceSignals {
        ContentResourceSignals {
            network: condition,
            battery: ContentResourceCondition::Allowed,
        }
    }

    fn budget(
        receiver: watch::Receiver<ContentResourceSignals>,
        call: Arc<AtomicBool>,
    ) -> Arc<SeederBudget> {
        Arc::new(SeederBudget::with_limits(
            receiver,
            1_000,
            2_000,
            2,
            Box::new(move || call.load(Ordering::Acquire)),
        ))
    }

    /// Two seeders taking from one budget together stay within its rate over 5 s, within 10 %.
    #[tokio::test(start_paused = true)]
    async fn two_seeders_share_one_rate() {
        let (_signals, receiver) = watch::channel(signals(ContentResourceCondition::Allowed));
        let budget = budget(receiver, Arc::default());
        let start = Instant::now();
        let window = Duration::from_secs(5);
        let sent = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut seeders = Vec::new();
        for _ in 0..2 {
            let (budget, sent) = (Arc::clone(&budget), Arc::clone(&sent));
            seeders.push(tokio::spawn(async move {
                loop {
                    budget.upload().take(100).await;
                    if Instant::now() >= start + window {
                        return;
                    }
                    sent.fetch_add(100, Ordering::AcqRel);
                }
            }));
        }
        for seeder in seeders {
            seeder.await.unwrap();
        }
        let total = sent.load(Ordering::Acquire);
        // 1 000 bytes per second for 5 s: 5 000, within 10 %.
        assert!((4_500..=5_500).contains(&total), "sent {total} bytes");
    }

    /// The download rate is its own: an upload does not use it up.
    #[tokio::test(start_paused = true)]
    async fn upload_and_download_are_separate() {
        let (_signals, receiver) = watch::channel(signals(ContentResourceCondition::Allowed));
        let budget = budget(receiver, Arc::default());
        let start = Instant::now();
        budget.upload().take(1_000).await;
        budget.download().take(2_000).await;
        budget.download().take(1).await;
        assert_eq!(Instant::now() - start, Duration::from_secs(1));
    }

    /// A constrained network, a call and a seeder start each pause; each ends on its own.
    #[tokio::test(start_paused = true)]
    async fn pauses_on_constrained_network_during_a_call_and_after_a_start() {
        let (sender, receiver) = watch::channel(signals(ContentResourceCondition::Allowed));
        let call = Arc::new(AtomicBool::new(false));
        let budget = budget(receiver, Arc::clone(&call));
        assert!(!budget.paused().any());

        sender.send_replace(signals(ContentResourceCondition::Constrained));
        assert!(budget.paused().constrained);
        sender.send_replace(signals(ContentResourceCondition::Unknown));
        assert!(!budget.paused().any(), "an unknown network never pauses");

        call.store(true, Ordering::Release);
        assert!(budget.paused().call);
        call.store(false, Ordering::Release);

        budget.note_start();
        assert!(budget.paused().starting);
        let waited = Instant::now();
        budget.wait_unpaused().await;
        assert!(Instant::now() - waited >= SEEDER_START_QUIET);
        assert!(!budget.paused().any());
    }

    /// The session permits are shared: past them none is handed out until one drops.
    #[tokio::test]
    async fn session_permits_run_out_and_come_back() {
        let (_signals, receiver) = watch::channel(signals(ContentResourceCondition::Allowed));
        let budget = budget(receiver, Arc::default());
        let first = budget.session_permit().expect("a first permit");
        let _second = budget.session_permit().expect("a second permit");
        assert!(budget.session_permit().is_none());
        drop(first);
        assert!(budget.session_permit().is_some());
    }
}
