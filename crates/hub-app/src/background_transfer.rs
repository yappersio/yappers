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
            self.assert_running(true);
        }
        BackgroundTransfer { transfers: self }
    }

    /// The system took the background window back: stop the work now and let
    /// its own resume path re-arm it.
    pub(crate) fn pause(&self) {
        if !self.paused.swap(true, Ordering::AcqRel) {
            self.assert_running(false);
            self.changed.notify_waiters();
        }
    }

    /// The app is back: transfers may run again.
    pub(crate) fn resume(&self) {
        if self.paused.swap(false, Ordering::AcqRel) {
            if self.active.load(Ordering::Acquire) > 0 {
                self.assert_running(true);
            }
            self.changed.notify_waiters();
        }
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

    fn assert_running(&self, running: bool) {
        let running = running && !self.is_paused();
        let count = self.active.load(Ordering::Acquire);
        if let Some(assertion) = self
            .assertion
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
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
        if self.transfers.active.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.transfers.assert_running(false);
        } else if !self.transfers.is_paused() {
            self.transfers.assert_running(true);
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
