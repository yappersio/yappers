//! The store checks that wait until after the open (R-STORE-3): run once on
//! a background thread so startup never waits for them, each finding logged,
//! and stopped between two checks when the application closes, so the thread
//! never holds the store, and with it the data folder's lock, past the
//! application.

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use hub_store::Store;

#[derive(Default)]
pub(crate) struct DeferredStoreAudits {
    cancel: Arc<AtomicBool>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl DeferredStoreAudits {
    /// Starts the pass for `store` on its own thread.
    pub(crate) fn start(&self, store: &Arc<Store>) {
        let store = Arc::clone(store);
        let cancel = Arc::clone(&self.cancel);
        #[cfg(test)]
        let gate = tests::take_gate();
        let spawned = std::thread::Builder::new()
            .name("store-audits".to_owned())
            .spawn(move || {
                #[cfg(test)]
                if let Some(gate) = gate {
                    let _ = gate.recv();
                }
                run(&store, &cancel);
            });
        match spawned {
            Ok(thread) => {
                *self.thread.lock().unwrap_or_else(PoisonError::into_inner) = Some(thread);
            }
            Err(error) => tracing::warn!(?error, "startup: the store checks could not start"),
        }
    }

    /// Waits for the pass to finish.
    #[cfg(test)]
    pub(crate) fn wait(&self) {
        if let Some(thread) = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = thread.join();
        }
    }
}

impl Drop for DeferredStoreAudits {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(thread) = self
            .thread
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = thread.join();
        }
    }
}

fn run(store: &Store, cancel: &AtomicBool) {
    for finding in store.run_deferred_audits_until(cancel) {
        tracing::warn!(
            table = finding.table,
            state = ?finding.state,
            reason = %finding.reason,
            "store table check failed"
        );
    }
    if cancel.load(Ordering::Acquire) {
        return;
    }
    match store.health() {
        Ok(health) => tracing::info!(
            budget_bytes = health.storage.budget_bytes,
            own_bytes = health.storage.own_bytes,
            cache_bytes = health.storage.cache_bytes,
            pending_bytes = health.storage.pending_bytes,
            full = health.storage.full,
            "store content storage"
        ),
        Err(error) => tracing::warn!(?error, "store content storage status unavailable"),
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, sync::mpsc};

    use crate::HubApp;

    thread_local! {
        /// A gate the next pass started on this thread waits on before its
        /// first check.
        static GATE: RefCell<Option<mpsc::Receiver<()>>> = const { RefCell::new(None) };
    }

    pub(super) fn take_gate() -> Option<mpsc::Receiver<()>> {
        GATE.with(|gate| gate.borrow_mut().take())
    }

    #[test]
    fn the_open_returns_before_the_deferred_checks_and_they_run_after() {
        let directory = tempfile::tempdir().unwrap();
        let (release, gate) = mpsc::channel();
        GATE.with(|slot| *slot.borrow_mut() = Some(gate));

        let app = HubApp::open(Some(directory.path())).unwrap();
        assert!(!app.store().health().unwrap().deferred_audits_done);

        release.send(()).unwrap();
        app.store_audits.wait();
        assert!(app.store().health().unwrap().deferred_audits_done);
    }

    #[test]
    fn closing_the_app_stops_the_pass_and_frees_the_data_folder() {
        let directory = tempfile::tempdir().unwrap();
        let (release, gate) = mpsc::channel::<()>();
        GATE.with(|slot| *slot.borrow_mut() = Some(gate));
        let app = HubApp::open(Some(directory.path())).unwrap();

        // The pass is still waiting at the gate when the app closes; dropping the sender lets it
        // go on, it sees the cancel and stops, and the drop waits for it.
        drop(release);
        drop(app);

        HubApp::open(Some(directory.path())).unwrap();
    }
}
