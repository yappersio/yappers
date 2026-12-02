//! Bounded background turns and fixed-field diagnostics never block foreground hinting.

use super::Shared;
use hub_core::mailbox::{ids::AllocationId, ops::FrameKind};
use hub_mailbox_store::{ClockSample, StoreError};
use std::sync::atomic::Ordering;

impl Shared {
    pub(in crate::mailbox) fn hint_result<T>(
        &self,
        kind: FrameKind,
        allocation: Option<AllocationId>,
        result: &Result<T, StoreError>,
    ) {
        if matches!(result, Err(StoreError::Poisoned)) {
            self.stop_if_poisoned();
        }
        let control = matches!(
            kind,
            FrameKind::AUTH
                | FrameKind::ALLOCATE
                | FrameKind::SLOT_SET
                | FrameKind::RESET
                | FrameKind::PLAN_SET
                | FrameKind::GRANT_BATCH
        );
        if ((control && result.is_ok()) || matches!(result, Err(StoreError::RetryLater)))
            && let Some(allocation) = allocation
            && let Ok(mut cursor) = self.maintenance.try_lock()
        {
            cursor.hint(allocation);
        }
        // Hints are disposable; the round-robin store scan covers a busy/full cursor.
    }
    #[cfg(test)]
    pub(in crate::mailbox) fn maintenance_pending(&self) -> bool {
        self.maintenance
            .try_lock()
            .is_ok_and(|cursor| cursor.has_pending())
    }
    pub(in crate::mailbox) fn maintain(&self) -> bool {
        let result = (|| {
            let sample = self.sample()?;
            let mut cursor = self.maintenance.lock().map_err(|_| StoreError::Poisoned)?;
            self.store()?.maintenance_turn(sample, &mut cursor)
        })();
        match result {
            Ok(progress) => {
                if progress.quarantine_stopped {
                    tracing::error!(target: "hub_mailbox::mailbox",
                        "mailbox maintenance stopped a task after repeated unreadable rows; inspect mailbox.quarantine");
                }
                if progress.quarantined > 0 {
                    tracing::warn!(target: "hub_mailbox::mailbox", rows = progress.quarantined,
                        "mailbox maintenance moved an unreadable row aside");
                }
                self.stats.add_expired(progress.expired_items);
                progress.more_due_work
            }
            Err(error) => {
                if matches!(error, StoreError::Poisoned) {
                    self.stop_if_poisoned();
                }
                tracing::warn!(target: "hub_mailbox::mailbox", error_code = ?error.code(),
                    "mailbox maintenance failed");
                false
            }
        }
    }
    pub(in crate::mailbox) fn sample(&self) -> Result<ClockSample, StoreError> {
        let sample = (self.config.clock)().ok_or(StoreError::Clock)?;
        let store = self.store()?;
        let mut health = store.clock_health(sample)?;
        if health.admission_frozen
            && let Some(settled) = store.settle_clock(sample)?
        {
            tracing::warn!(target: "hub_mailbox::mailbox",
                old_floor_ms = health.floor_ms, floor_ms = settled.floor_ms,
                "mailbox clock ran steadily while frozen; trusting it again");
            health = settled;
        }
        if self.frozen.swap(health.admission_frozen, Ordering::AcqRel) != health.admission_frozen {
            tracing::warn!(target: "hub_mailbox::mailbox",
                admission_frozen = health.admission_frozen, floor_ms = health.floor_ms,
                "mailbox clock health changed");
        }
        Ok(sample)
    }
}

#[cfg(test)]
mod tests;
