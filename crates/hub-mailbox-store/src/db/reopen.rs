//! Same-image recovery drops poisoned handles without replaying a failed operation.
use super::Store;
use crate::{ClockSample, Result};

impl Store {
    /// A backend I/O failure requires dropping redb's poisoned handles before reuse.
    pub fn needs_reopen(&self) -> bool {
        self.message_disk.failed() || self.ledger_disk.failed()
    }

    /// A panic while one of this store's locks was held left it poisoned
    /// (SRV-11). Every later write would refuse with `Poisoned`, so the host
    /// must stop the service and let its supervisor start a fresh process.
    pub fn poisoned(&self) -> bool {
        self.writer.is_poisoned()
            || self.clock.is_poisoned()
            || self.grant_digest_jobs.is_poisoned()
            || self.authority_reads.poisoned()
    }

    /// Reopens the same images and identities, preserving all durable admission floors.
    pub fn reopen(self, sample: ClockSample) -> Result<Self> {
        let config = self.config.clone();
        let message = self.message_path.clone();
        let ledger = self.ledger_path.clone();
        let incarnation = self.incarnation.0;
        drop(self);
        // One retry; no request is replayed and no failed commit is reported as accepted.
        Self::open_images(
            &message,
            &ledger,
            config.clone(),
            sample,
            incarnation,
            false,
        )
        .or_else(|_| Self::open_images(&message, &ledger, config, sample, incarnation, false))
    }
}
