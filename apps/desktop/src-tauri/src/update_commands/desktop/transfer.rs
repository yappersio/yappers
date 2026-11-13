//! The one update transfer a desktop app runs at a time, and its cancellation.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Notify;

pub(super) struct Transfer<R> {
    pub(super) operation: u64,
    pub(super) cancel: Arc<Notify>,
    pub(super) finished: Arc<Notify>,
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) ready: Option<R>,
}

impl<R> Transfer<R> {
    pub(super) fn new(operation: u64) -> Self {
        Self {
            operation,
            cancel: Arc::new(Notify::new()),
            finished: Arc::new(Notify::new()),
            cancelled: Arc::new(AtomicBool::new(false)),
            ready: None,
        }
    }
}

/// The live transfer, plus a cancel that reached the app before its download registered.
/// The early cancel refuses only the very next download, and only when the ids match, so a
/// made-up id (such as `u64::MAX`) cannot block later downloads.
pub(super) struct Slot<R> {
    pub(super) transfer: Option<Transfer<R>>,
    early_cancel: Option<u64>,
}

impl<R> Default for Slot<R> {
    fn default() -> Self {
        Self {
            transfer: None,
            early_cancel: None,
        }
    }
}

impl<R> Slot<R> {
    pub(super) fn begin(&mut self, transfer: Transfer<R>) -> Result<(), &'static str> {
        if self.early_cancel.take() == Some(transfer.operation) {
            return Err("update_cancelled");
        }
        if self.transfer.is_some() {
            return Err("update_busy");
        }
        self.transfer = Some(transfer);
        Ok(())
    }

    /// Cancels the live transfer when `operation` is its id. Returns the notifier to wait on
    /// while that transfer is still downloading.
    pub(super) fn cancel(&mut self, operation: u64) -> Option<Arc<Notify>> {
        let Some(transfer) = self.transfer.as_ref() else {
            self.early_cancel = Some(operation);
            return None;
        };
        if transfer.operation != operation {
            return None;
        }
        transfer.cancelled.store(true, Ordering::Release);
        transfer.cancel.notify_one();
        if transfer.ready.is_some() {
            self.transfer = None;
            None
        } else {
            Some(transfer.finished.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bogus_cancel_id_does_not_block_later_downloads() {
        let mut slot = Slot::<()>::default();
        assert!(slot.cancel(u64::MAX).is_none());
        assert_eq!(slot.begin(Transfer::new(1)), Ok(()));
        // A bogus id does not touch the live transfer either.
        assert!(slot.cancel(u64::MAX).is_none());
        let live = slot.transfer.as_ref().unwrap();
        assert!(!live.cancelled.load(Ordering::Acquire));
    }

    #[test]
    fn a_cancel_that_arrives_before_its_download_refuses_only_that_download() {
        let mut slot = Slot::<()>::default();
        assert!(slot.cancel(5).is_none());
        assert_eq!(slot.begin(Transfer::new(5)), Err("update_cancelled"));
        assert_eq!(slot.begin(Transfer::new(5)), Ok(()));
    }

    #[test]
    fn an_early_cancel_for_another_id_is_dropped_by_the_next_download() {
        let mut slot = Slot::<()>::default();
        assert!(slot.cancel(7).is_none());
        assert_eq!(slot.begin(Transfer::new(1)), Ok(()));
        slot.transfer = None;
        assert_eq!(slot.begin(Transfer::new(7)), Ok(()));
    }

    #[test]
    fn cancelling_the_live_transfer_waits_for_it_or_clears_a_ready_one() {
        let mut slot = Slot::<()>::default();
        slot.begin(Transfer::new(2)).unwrap();
        assert_eq!(slot.begin(Transfer::new(3)), Err("update_busy"));
        assert!(slot.cancel(2).is_some());
        assert!(
            slot.transfer
                .as_ref()
                .unwrap()
                .cancelled
                .load(Ordering::Acquire)
        );

        let mut slot = Slot::<()>::default();
        slot.begin(Transfer::new(4)).unwrap();
        slot.transfer.as_mut().unwrap().ready = Some(());
        assert!(slot.cancel(4).is_none());
        assert!(slot.transfer.is_none());
    }
}
