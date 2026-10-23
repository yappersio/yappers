//! What the harness itself costs a bot's process, kept apart so the bloat
//! report can read the product's CPU alone: the time the bot's own tasks
//! spend inside their polls, per name -- `watcher` for the view polling
//! ([`super::watcher`]), `cmd:<name>` for each command the orchestrator
//! sends. A poll runs on one thread from start to end; Windows measures
//! that thread's CPU time, excluding waits and preemption (other platforms
//! retain a wall-time fallback). The app code a poll
//! runs inline (a store read, `block_in_place` store work) counts with it,
//! work the app hands to other tasks does not. Blocking work a command
//! runs itself is added with [`Busy::add`]: the attachments the harness
//! generates ([`GENERATE_FILES`]) and the downloads it hashes
//! ([`HASH_FILES`]), each under its own name, and a measurement command's
//! own blocking reads under the command's name.

use std::{
    collections::BTreeMap,
    future::Future,
    sync::{Mutex, PoisonError},
    time::Duration,
};

#[cfg(not(windows))]
use std::time::Instant;

use serde_json::{Value, json};

/// The busy name of the view polling.
pub const WATCHER: &str = "watcher";
/// The busy name of generating a send's files.
pub const GENERATE_FILES: &str = "harness:generate_files";
/// The busy name of hashing a downloaded file.
pub const HASH_FILES: &str = "harness:hash_files";

/// The busy name of a command.
pub fn command(name: &str) -> String {
    format!("cmd:{name}")
}

/// Each timer stays within one synchronous poll or blocking closure, even when
/// successive polls of the future run on different executor threads.
struct CpuTimer {
    #[cfg(windows)]
    started: Option<u64>,
    #[cfg(not(windows))]
    started: Instant,
}

impl CpuTimer {
    fn start() -> Self {
        Self {
            #[cfg(windows)]
            started: thread_cpu_ns(),
            #[cfg(not(windows))]
            started: Instant::now(),
        }
    }

    fn elapsed(self) -> Duration {
        #[cfg(windows)]
        return Duration::from_nanos(cpu_delta_ns(self.started, thread_cpu_ns()));
        #[cfg(not(windows))]
        self.started.elapsed()
    }
}

#[cfg(windows)]
fn cpu_delta_ns(start: Option<u64>, end: Option<u64>) -> u64 {
    start
        .zip(end)
        .map_or(0, |(start, end)| end.saturating_sub(start))
}

#[cfg(windows)]
fn file_time_ns(kernel: u64, user: u64) -> u64 {
    kernel.saturating_add(user).saturating_mul(100)
}

#[cfg(windows)]
fn thread_cpu_ns() -> Option<u64> {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentThread, GetThreadTimes},
    };
    let mut created: FILETIME = unsafe { std::mem::zeroed() };
    let mut exited = created;
    let mut kernel = created;
    let mut user = created;
    // SAFETY: the pseudo-handle names this calling thread; all four outputs are live FILETIMEs.
    let ok = unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return None;
    }
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    Some(file_time_ns(ticks(kernel), ticks(user)))
}

/// `work` that also answers how long it ran, for blocking work run off a
/// call's polls.
pub fn timing<T>(work: impl FnOnce() -> T) -> impl FnOnce() -> (T, Duration) {
    move || {
        let started = CpuTimer::start();
        let value = work();
        (value, started.elapsed())
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Totals {
    calls: u64,
    busy: Duration,
    max: Duration,
}

/// The busy time per name since the bot started.
#[derive(Default)]
pub struct Busy {
    totals: Mutex<BTreeMap<String, Totals>>,
}

/// Records one call's busy time when the call ends, finished or dropped.
struct Call<'a> {
    busy: &'a Busy,
    name: &'a str,
    spent: Duration,
}

impl Drop for Call<'_> {
    fn drop(&mut self) {
        let mut totals = self
            .busy
            .totals
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = totals.entry(self.name.to_owned()).or_default();
        entry.calls += 1;
        entry.busy += self.spent;
        entry.max = entry.max.max(self.spent);
    }
}

impl Busy {
    /// Runs `future` as one call of `name`, summing the time spent in its
    /// polls.
    pub async fn timed<F: Future>(&self, name: &str, future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut call = Call {
            busy: self,
            name,
            spent: Duration::ZERO,
        };
        std::future::poll_fn(|context| {
            let started = CpuTimer::start();
            let poll = future.as_mut().poll(context);
            call.spent += started.elapsed();
            poll
        })
        .await
    }

    /// Adds `spent` to `name`'s busy time without counting a call: blocking
    /// work a call of `name` ran off its own polls.
    pub fn add(&self, name: &str, spent: Duration) {
        let mut totals = self.totals.lock().unwrap_or_else(PoisonError::into_inner);
        totals.entry(name.to_owned()).or_default().busy += spent;
    }

    /// Every name's calls, busy nanoseconds and slowest call (its polls).
    pub fn snapshot(&self) -> Value {
        let totals = self.totals.lock().unwrap_or_else(PoisonError::into_inner);
        Value::Array(
            totals
                .iter()
                .map(|(name, totals)| {
                    json!({
                        "name": name,
                        "calls": totals.calls,
                        "busyNs": nanos(totals.busy),
                        "maxNs": nanos(totals.max),
                    })
                })
                .collect(),
        )
    }
}

fn nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn burn_cpu(duration: Duration) {
        let started = CpuTimer::start();
        while {
            #[cfg(windows)]
            {
                started
                    .started
                    .zip(thread_cpu_ns())
                    .is_some_and(|(a, b)| b.saturating_sub(a) < nanos(duration))
            }
            #[cfg(not(windows))]
            {
                started.started.elapsed() < duration
            }
        } {
            std::hint::spin_loop();
        }
    }

    #[cfg(windows)]
    #[test]
    fn thread_times_are_100_nanosecond_ticks_and_saturate() {
        assert_eq!(file_time_ns(3, 7), 1_000);
        assert_eq!(file_time_ns(1 << 32, 5), 429_496_730_100);
        assert_eq!(file_time_ns(u64::MAX, 1), u64::MAX);
        assert_eq!(cpu_delta_ns(Some(100), Some(350)), 250);
        assert_eq!(cpu_delta_ns(Some(350), Some(100)), 0);
        assert_eq!(cpu_delta_ns(None, Some(350)), 0);
        assert_eq!(cpu_delta_ns(Some(100), None), 0);
    }

    #[cfg(windows)]
    #[test]
    fn blocking_wait_does_not_count_as_harness_cpu() {
        let (_, spent) = timing(|| std::thread::sleep(Duration::from_millis(100)))();
        assert!(
            spent < Duration::from_millis(50),
            "sleep charged {spent:?} of CPU"
        );
    }

    #[tokio::test]
    async fn a_timed_call_counts_its_polls_and_blocking_work_adds_time() {
        let busy = Busy::default();
        let value = busy
            .timed("cmd:test", async {
                burn_cpu(Duration::from_millis(5));
                tokio::task::yield_now().await;
                burn_cpu(Duration::from_millis(5));
                7
            })
            .await;
        assert_eq!(value, 7);
        busy.add("cmd:test", Duration::from_millis(3));
        let snapshot = busy.snapshot();
        let row = &snapshot[0];
        assert_eq!(row["name"], "cmd:test");
        assert_eq!(row["calls"], 1);
        assert!(row["busyNs"].as_u64().unwrap() >= 13_000_000);
        assert!(row["maxNs"].as_u64().unwrap() >= 10_000_000);
    }
}
