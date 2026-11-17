//! Hands the memory the Windows process heaps hold committed but free back to the OS once a
//! minute (`HeapSetInformation` with `HeapOptimizeResources` over every heap): under load the
//! default heap kept about 150 MB committed beyond what was allocated. It runs on its own
//! thread, never on an async worker. `YAPPERS_HEAP_TRIM=0` turns it off (the memory A/B);
//! other platforms have nothing to do.

use std::sync::atomic::{AtomicU64, Ordering};

/// The trims done since the process started, and the last one's duration in microseconds.
static TRIMS: AtomicU64 = AtomicU64::new(0);
static LAST_TRIM_MICROS: AtomicU64 = AtomicU64::new(0);

/// Starts the trim thread once per process; later calls do nothing.
pub(crate) fn start() {
    #[cfg(windows)]
    {
        const INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);
        static STARTED: std::sync::Once = std::sync::Once::new();
        STARTED.call_once(|| {
            if std::env::var_os("YAPPERS_HEAP_TRIM").is_some_and(|value| value == "0") {
                return;
            }
            let spawned = std::thread::Builder::new()
                .name("yappers-heap-trim".into())
                .stack_size(256 * 1024)
                .spawn(|| {
                    loop {
                        std::thread::sleep(INTERVAL);
                        if let Err(error) = trim() {
                            tracing::debug!(%error, "heap trim failed");
                        }
                    }
                });
            if let Err(error) = spawned {
                tracing::warn!(%error, "heap trim thread unavailable");
            }
        });
    }
}

/// One trim of every heap of the process, counted in [`stats`].
#[cfg(windows)]
pub(crate) fn trim() -> windows::core::Result<()> {
    use windows::Win32::System::{
        Memory::{HeapOptimizeResources, HeapSetInformation},
        SystemServices::{
            HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
        },
    };
    let information = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    let started = std::time::Instant::now();
    // SAFETY: no heap handle means every heap of the process; the information is a live value
    // of the size passed, which the call only reads.
    let result = unsafe {
        HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some(std::ptr::from_ref(&information).cast()),
            size_of::<HEAP_OPTIMIZE_RESOURCES_INFORMATION>(),
        )
    };
    let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    LAST_TRIM_MICROS.store(micros, Ordering::Relaxed);
    TRIMS.fetch_add(1, Ordering::Relaxed);
    result
}

/// One trim now, at a swap: the old account's memory goes back to the OS before the next one
/// starts. Other platforms have nothing to trim.
pub(crate) fn trim_now() {
    #[cfg(windows)]
    if let Err(error) = trim() {
        tracing::debug!(%error, "heap trim after a swap failed");
    }
}

/// The trims done since the process started and the last one's duration in microseconds.
#[cfg_attr(not(feature = "swarm-hooks"), allow(dead_code))]
pub(crate) fn stats() -> (u64, u64) {
    (
        TRIMS.load(Ordering::Relaxed),
        LAST_TRIM_MICROS.load(Ordering::Relaxed),
    )
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn a_trim_of_every_heap_succeeds_and_is_counted() {
        let (before, _) = super::stats();
        super::trim().unwrap();
        assert!(super::stats().0 > before);
    }
}
