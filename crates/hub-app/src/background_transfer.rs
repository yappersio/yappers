//! FT-08: the window a phone grants a running file transfer.
//!
//! iOS suspends an app a few seconds after it leaves the screen unless a
//! background-task assertion covers the work. A transfer begins one assertion
//! while at least one transfer runs (the platform hook is installed by the
//! desktop host), and ends it when the last one ends. The system's expiry
//! callback pauses transfers ([`HubApp::pause_attachment_transfers`]): the
//! transfer future is dropped, its download stays due in the retry book, and
//! [`HubApp::resume_attachment_transfers`] makes every wait due at once, so the
//! resume path picks it up from its verified prefix.
//!
//! The Android host installs the same hook on its `dataSync` foreground
//! service ([`crate::HubApp::set_attachment_transfer_assertion`]); the count
//! lets its quiet notification name how many transfers run.

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use tokio::sync::Notify;

/// A platform's background window: `true` begins or renews it, `false` ends
/// it, and the count is how many transfers run right now. iOS begins one
/// background task; Android starts one `dataSync` service.
pub type TransferAssertion = Arc<dyn Fn(bool, usize) + Send + Sync>;

#[derive(Default)]
pub(crate) struct BackgroundTransfers {
    active: AtomicUsize,
    paused: AtomicBool,
    changed: Notify,
    assertion: Mutex<Option<TransferAssertion>>,
    /// Runs once, in the next signal, just before it takes the assertion lock: a test stalls
    /// one thread there while another begins.
    #[cfg(test)]
    before_signal: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl BackgroundTransfers {
    /// Installs the platform assertion. A transfer already running when the
    /// host installs it signals on its next start, end or resume.
    pub(crate) fn set_assertion(&self, assertion: TransferAssertion) {
        *self
            .assertion
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(assertion);
    }

    /// Counts one transfer running until the guard drops.
    pub(crate) fn begin(&self) -> BackgroundTransfer<'_> {
        self.active.fetch_add(1, Ordering::AcqRel);
        if !self.is_paused() {
            self.signal();
        }
        BackgroundTransfer { transfers: self }
    }

    /// The system took the background window back: stop the work now and let
    /// its own resume path re-arm it.
    pub(crate) fn pause(&self) {
        if !self.paused.swap(true, Ordering::AcqRel) {
            self.signal();
            self.changed.notify_waiters();
        }
    }

    /// The app is back: transfers may run again. Answers whether a pause was lifted.
    pub(crate) fn resume(&self) -> bool {
        if !self.paused.swap(false, Ordering::AcqRel) {
            return false;
        }
        if self.active.load(Ordering::Acquire) > 0 {
            self.signal();
        }
        self.changed.notify_waiters();
        true
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    /// Completes once transfers are paused.
    pub(crate) async fn wait_paused(&self) {
        self.wait_for(true).await;
    }

    /// Completes once transfers may run again.
    pub(crate) async fn wait_resumed(&self) {
        self.wait_for(false).await;
    }

    async fn wait_for(&self, paused: bool) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.is_paused() == paused {
                return;
            }
            changed.await;
        }
    }

    /// Signals the platform the window the transfers need now. The count and the pause are
    /// read under the assertion lock, so a begin and an end that cross still leave the last
    /// signal matching the transfers that run (M6).
    fn signal(&self) {
        #[cfg(test)]
        {
            let stall = self
                .before_signal
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(stall) = stall {
                stall();
            }
        }
        let assertion = self
            .assertion
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let count = self.active.load(Ordering::Acquire);
        let running = count > 0 && !self.is_paused();
        if let Some(assertion) = assertion.as_ref() {
            assertion(running, count);
        }
    }
}

/// One transfer's claim on the app's background window.
pub struct BackgroundTransfer<'a> {
    transfers: &'a BackgroundTransfers,
}

impl Drop for BackgroundTransfer<'_> {
    fn drop(&mut self) {
        // The last end releases the window even while paused; any other end renews the count.
        let last = self.transfers.active.fetch_sub(1, Ordering::AcqRel) == 1;
        if last || !self.transfers.is_paused() {
            self.transfers.signal();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_transfer_updates_the_platform_count_and_the_last_end_releases_it() {
        let transfers = BackgroundTransfers::default();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        transfers.set_assertion(Arc::new(move |running, count| {
            recorded.lock().unwrap().push((running, count));
        }));
        let first = transfers.begin();
        let second = transfers.begin();
        assert_eq!(
            *calls.lock().unwrap(),
            vec![(true, 1), (true, 2)],
            "each running transfer is counted"
        );
        drop(first);
        assert_eq!(
            *calls.lock().unwrap(),
            vec![(true, 1), (true, 2), (true, 1)],
            "the window stays for the one still running"
        );
        drop(second);
        assert_eq!(
            *calls.lock().unwrap(),
            vec![(true, 1), (true, 2), (true, 1), (false, 0)],
            "the last transfer releases the window"
        );
    }

    #[test]
    fn a_service_timeout_releases_the_window_and_a_resume_reclaims_it_for_running_work() {
        let transfers = BackgroundTransfers::default();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        transfers.set_assertion(Arc::new(move |running, count| {
            recorded.lock().unwrap().push((running, count));
        }));
        let _transfer = transfers.begin();
        transfers.pause();
        assert!(transfers.is_paused());
        transfers.resume();
        assert!(!transfers.is_paused());
        assert_eq!(
            *calls.lock().unwrap(),
            vec![(true, 1), (false, 1), (true, 1)]
        );
    }

    #[test]
    fn a_repeated_timeout_pauses_once_and_one_resume_rearms_the_transfer() {
        let transfers = BackgroundTransfers::default();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        transfers.set_assertion(Arc::new(move |running, count| {
            recorded.lock().unwrap().push((running, count));
        }));
        let _transfer = transfers.begin();
        transfers.pause();
        transfers.pause();
        assert!(transfers.is_paused());
        transfers.resume();
        assert_eq!(
            *calls.lock().unwrap(),
            vec![(true, 1), (false, 1), (true, 1)],
            "a repeated timeout releases once; one resume re-arms the same transfer"
        );
    }

    /// M6: the last transfer ending while another begins never leaves the window released for
    /// the one that runs. The ending thread stalls just before it signals while the next
    /// transfer begins and signals in full.
    #[test]
    fn an_end_crossing_a_begin_leaves_the_window_held_for_the_running_transfer() {
        let transfers = BackgroundTransfers::default();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        transfers.set_assertion(Arc::new(move |running, count| {
            recorded.lock().unwrap().push((running, count));
        }));
        let ending = transfers.begin();
        let (stalled, at_stall) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        *transfers.before_signal.lock().unwrap() = Some(Box::new(move || {
            stalled.send(()).unwrap();
            released.recv().unwrap();
        }));
        std::thread::scope(|scope| {
            let end = scope.spawn(move || drop(ending));
            at_stall.recv().unwrap();
            let running = transfers.begin();
            release.send(()).unwrap();
            end.join().unwrap();
            let calls = calls.lock().unwrap().clone();
            assert_eq!(
                calls.last(),
                Some(&(true, 1)),
                "the window was released while a transfer runs: {calls:?}"
            );
            drop(running);
        });
    }

    /// M5: a resume reports whether it lifted a pause, so a plain return to the app wakes no
    /// retry early.
    #[test]
    fn a_resume_reports_whether_it_lifted_a_pause() {
        let transfers = BackgroundTransfers::default();
        assert!(!transfers.resume(), "nothing was paused");
        transfers.pause();
        assert!(transfers.resume());
        assert!(!transfers.resume(), "the pause is already lifted");
    }

    #[tokio::test(start_paused = true)]
    async fn pause_and_resume_wake_the_waiters_that_asked() {
        let transfers = BackgroundTransfers::default();
        let paused = transfers.wait_paused();
        tokio::pin!(paused);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut paused)
                .await
                .is_err()
        );
        transfers.pause();
        tokio::time::timeout(std::time::Duration::from_millis(10), &mut paused)
            .await
            .expect("a pause wakes the waiter");
        let resumed = transfers.wait_resumed();
        tokio::pin!(resumed);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut resumed)
                .await
                .is_err()
        );
        transfers.resume();
        tokio::time::timeout(std::time::Duration::from_millis(10), &mut resumed)
            .await
            .expect("a resume wakes the waiter");
    }
}
