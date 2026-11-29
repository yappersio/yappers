//! Replace poisoned handles only after every service-owned store snapshot is released.
use super::{Service, Shared};
use hub_mailbox_store::{Store, StoreError};
use std::{sync::Arc, time::Duration};

impl Shared {
    /// SRV-11: a panic while a lock was held leaves it poisoned, and every
    /// later request would refuse with `Poisoned` while the process stays up.
    /// Stop instead, so the host supervisor (systemd `Restart=on-failure`)
    /// starts a fresh process; no durable state depends on the poisoned lock.
    pub(in crate::mailbox) fn stop_if_poisoned(&self) -> bool {
        let poisoned = self.store.is_poisoned()
            || self.maintenance.is_poisoned()
            || self.description.is_poisoned()
            || self.signals.poisoned()
            || self
                .store
                .lock()
                .ok()
                .and_then(|store| store.as_ref().map(|store| store.poisoned()))
                .unwrap_or(false);
        if poisoned && !self.failed.send_replace(true) {
            tracing::warn!(target: "hub_mailbox::mailbox",
                "mailbox lock poisoned by a panic; stopping service for a supervised restart");
            self.pools.close();
        }
        poisoned
    }

    pub(in crate::mailbox) fn store(&self) -> Result<Arc<Store>, StoreError> {
        if *self.failed.borrow() || self.stop_if_poisoned() {
            return Err(StoreError::Poisoned);
        }
        let mut current = self.store.lock().map_err(|_| StoreError::Poisoned)?;
        if current.as_ref().is_some_and(|store| store.needs_reopen()) {
            let sample = (self.config.clock)().ok_or(StoreError::Clock)?;
            let mut old = current.take().ok_or(StoreError::Poisoned)?;
            for attempt in 0..3 {
                match Arc::try_unwrap(old) {
                    Ok(store) => {
                        tracing::warn!(target: "hub_mailbox::mailbox", "mailbox storage I/O failed; reopening database");
                        match store.reopen(sample) {
                            Ok(store) => *current = Some(Arc::new(store)),
                            Err(error) => {
                                tracing::warn!(target: "hub_mailbox::mailbox", error_code = ?error.code(),
                                    "mailbox database reopen failed; stopping service");
                                self.failed.send_replace(true);
                                self.pools.close();
                                return Err(error);
                            }
                        }
                        break;
                    }
                    Err(store) => old = store,
                }
                if attempt == 2 {
                    *current = Some(old);
                    tracing::warn!(target: "hub_mailbox::mailbox",
                        "mailbox database handles did not drain; stopping service");
                    self.failed.send_replace(true);
                    self.pools.close();
                    return Err(StoreError::Poisoned);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        current.as_ref().cloned().ok_or(StoreError::Poisoned)
    }
}

impl Service {
    /// A failed reopen requires the host supervisor to restart this fail-closed service.
    pub async fn storage_failed(&self) {
        let mut failed = self.shared.failed.subscribe();
        let _ = failed.wait_for(|failed| *failed).await;
    }
}

#[cfg(test)]
mod tests;
