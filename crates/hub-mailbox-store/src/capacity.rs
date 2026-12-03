//! Injected filesystem headroom policy for protected record/control writes.
//! No platform probes or network calls live in storage; the service supplies one.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

/// Returns currently available filesystem bytes for the supplied database path.
/// The service supplies a native probe; absence refuses protected physical writes.
pub type CapacityProbe = Arc<dyn Fn(&Path) -> io::Result<u64> + Send + Sync>;

/// Commit-scoped growth policy independent of the file handle's lifetime.
pub(crate) struct BackendState {
    path: PathBuf,
    probe: Option<CapacityProbe>,
    reserve: AtomicU64,
    failed: AtomicBool,
    #[cfg(any(test, feature = "swarm-hooks"))]
    fault_hook: std::sync::Mutex<Option<FaultHook>>,
}

impl BackendState {
    /// Starts unprotected; record/control commits enable the inbox reserve and inbox body
    /// commits the smaller body floor.
    pub(crate) fn new(path: PathBuf, probe: Option<CapacityProbe>) -> Self {
        Self {
            path,
            probe,
            reserve: AtomicU64::new(0),
            failed: AtomicBool::new(false),
            #[cfg(any(test, feature = "swarm-hooks"))]
            fault_hook: std::sync::Mutex::new(None),
        }
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    pub(crate) fn record_io<T>(&self, result: io::Result<T>) -> io::Result<T> {
        if result.is_err() {
            self.failed.store(true, Ordering::Release);
        }
        result
    }

    /// The store's serialized writer holds this guard until commit completes.
    pub(crate) fn protect(&self, reserve: u64) -> ProtectionGuard<'_> {
        let previous = self.reserve.swap(reserve, Ordering::SeqCst);
        ProtectionGuard {
            state: self,
            previous,
        }
    }

    /// Refuses only real protected growth that cannot leave the configured reserve.
    pub(crate) fn check_growth(&self, current: u64, requested: u64) -> io::Result<()> {
        if requested <= current {
            return Ok(());
        }
        self.check_reserved(requested - current)
    }

    /// Every protected write may allocate sparse or copy-on-write extents even
    /// inside logical EOF. Conservatively probe again for its full byte length.
    pub(crate) fn check_write(&self, bytes: u64) -> io::Result<()> {
        self.check_reserved(bytes)
    }

    fn check_reserved(&self, bytes: u64) -> io::Result<()> {
        let reserve = self.reserve.load(Ordering::SeqCst);
        if bytes == 0 || reserve == 0 {
            return Ok(());
        }
        let probe = self.probe.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::StorageFull,
                "protected file writes require a capacity probe",
            )
        })?;
        let required = bytes.checked_add(reserve).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::StorageFull,
                "protected file growth exceeds headroom",
            )
        })?;
        if probe(&self.path)? < required {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "protected filesystem reserve reached",
            ));
        }
        Ok(())
    }

    #[cfg(any(test, feature = "swarm-hooks"))]
    /// Installs a synthetic filesystem failure or process-exit boundary for tests.
    pub(crate) fn set_fault_hook(&self, hook: Option<FaultHook>) -> io::Result<()> {
        *self
            .fault_hook
            .lock()
            .map_err(|_| io::Error::other("backend fault hook poisoned"))? = hook;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn fault_hook(&self) -> io::Result<Option<FaultHook>> {
        Ok(self
            .fault_hook
            .lock()
            .map_err(|_| io::Error::other("backend fault hook poisoned"))?
            .clone())
    }

    #[cfg(any(test, feature = "swarm-hooks"))]
    /// Invokes a cloned hook without holding the hook-registration mutex.
    pub(crate) fn notify(&self, event: BackendEvent) -> io::Result<()> {
        let hook = self
            .fault_hook
            .lock()
            .map_err(|_| io::Error::other("backend fault hook poisoned"))?
            .clone();
        if let Some(hook) = hook {
            hook(event)?;
        }
        Ok(())
    }
}

/// Restores the caller's previous serialized commit policy even on early return.
pub(crate) struct ProtectionGuard<'a> {
    state: &'a BackendState,
    previous: u64,
}
impl Drop for ProtectionGuard<'_> {
    fn drop(&mut self) {
        self.state.reserve.store(self.previous, Ordering::SeqCst);
    }
}

#[cfg(any(test, feature = "swarm-hooks"))]
/// Deterministic test-only I/O boundary callback, never compiled into production.
pub(crate) type FaultHook = Arc<dyn Fn(BackendEvent) -> io::Result<()> + Send + Sync>;

#[cfg(any(test, feature = "swarm-hooks"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Real file-operation boundaries exposed to crash and failure tests.
pub(crate) enum BackendEvent {
    /// Immediately before flushing buffered data to storage.
    BeforeSync,
    /// Immediately after a successful flush, before reporting it to redb.
    AfterSync,
    /// Before writing any bytes, after the headroom guard accepts growth.
    BeforeWrite,
    /// Before changing file length, after the headroom guard accepts growth.
    BeforeResize,
}
