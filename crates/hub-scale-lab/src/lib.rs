//! The scale lab, step 1 (`docs/design/proposals/P-SCALE-LAB.md`): what one
//! event costs a device as a Space grows in members and an account grows in
//! history, measured on real stores built through the public APIs.
//!
//! - [`space`] and [`dm`] generate the stores: a Space of N members and C
//!   channels with signed governance from deterministic seeds
//!   ([`member::PoolMember`]), and an account with DM history.
//! - [`probe`] reads a closed store from outside: rows and stored bytes per
//!   redb table, and the file size.
//! - [`measure`] runs events on one device between two probes and times
//!   them; [`report`] writes one markdown table per scenario to
//!   `target/scale-lab/`.
//! - [`scenarios`] holds the step 1 scenarios on today's code.
//!
//! Every store lives in a temp dir under `target/scale-lab/tmp/` that is
//! deleted when dropped, also on panic ([`disk`]). Nothing is written into
//! the repo.

pub mod device;
pub mod disk;
pub mod dm;
pub mod measure;
pub mod member;
pub mod probe;
pub mod report;
pub mod scenarios;
pub mod space;

use std::{
    fmt,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use hub_crypto::{EntropyError, EntropySource};

/// The member counts every ordinary `cargo test` run measures: the budget
/// rule compares the second against the first.
pub const NORMAL_SIZES: [usize; 2] = [50, 500];

/// The member counts the opt-in big runs measure when `SCALE_LAB_SIZES` is
/// unset.
pub const DEFAULT_BIG_SIZES: [usize; 2] = [5_000, 20_000];

/// A lab failure: what went wrong, with the context it happened in. Every
/// generator and scenario returns it, so a big run can record a size that
/// today's code cannot build or apply instead of aborting the whole run.
pub struct LabError(String);

impl LabError {
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Debug for LabError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl fmt::Display for LabError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

pub type LabResult<T> = Result<T, LabError>;

/// Turns any error into a [`LabError`] naming the step that failed.
pub trait LabContext<T> {
    fn lab(self, context: &str) -> LabResult<T>;
}

impl<T, E: fmt::Debug> LabContext<T> for Result<T, E> {
    fn lab(self, context: &str) -> LabResult<T> {
        self.map_err(|error| LabError(format!("{context}: {error:?}")))
    }
}

/// The lab's logical clock: every authored operation gets the next
/// millisecond, so a fixture never reads the wall clock and its operations
/// stay ordered and inside every expiry they carry.
#[derive(Debug)]
pub struct LabClock(AtomicU64);

impl LabClock {
    #[must_use]
    pub const fn new(start_ms: u64) -> Self {
        Self(AtomicU64::new(start_ms))
    }

    pub fn now(&self) -> u64 {
        self.0.fetch_add(1, Ordering::Relaxed)
    }
}

/// Deterministic entropy: a blake3 stream keyed by a label and a seed, so a
/// generated member is the same account in every run.
pub struct LabEntropy(blake3::OutputReader);

impl LabEntropy {
    #[must_use]
    pub fn new(label: &str, seed: u64) -> Self {
        let mut hasher = blake3::Hasher::new_derive_key("hub-scale-lab entropy v1");
        hasher.update(label.as_bytes());
        hasher.update(&seed.to_le_bytes());
        Self(hasher.finalize_xof())
    }

    pub fn bytes<const N: usize>(&mut self) -> [u8; N] {
        let mut bytes = [0_u8; N];
        self.0.fill(&mut bytes);
        bytes
    }
}

impl EntropySource for LabEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0.fill(destination);
        Ok(())
    }
}

static MEASURE_LOCK: Mutex<()> = Mutex::new(());

/// Held while events are timed, so the tests of one binary, which the
/// harness runs on parallel threads, never time their events at once.
/// Generation runs outside it, in parallel.
pub fn measure_lock() -> MutexGuard<'static, ()> {
    MEASURE_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The member counts of a big run: `SCALE_LAB_SIZES` (comma-separated),
/// else [`DEFAULT_BIG_SIZES`].
#[must_use]
pub fn big_sizes() -> Vec<usize> {
    let parsed: Vec<usize> = std::env::var("SCALE_LAB_SIZES")
        .ok()
        .map(|value| {
            value
                .split(',')
                .filter_map(|part| part.trim().parse().ok())
                .filter(|size| *size >= 3)
                .collect()
        })
        .unwrap_or_default();
    if parsed.is_empty() {
        DEFAULT_BIG_SIZES.to_vec()
    } else {
        parsed
    }
}
