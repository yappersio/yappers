//! Replace poisoned handles only after every service-owned store snapshot is released.
use super::{Service, Shared};
use hub_mailbox_store::{Store, StoreError};
use std::{sync::Arc, time::Duration};

impl Shared {
    pub(in crate::mailbox) fn store(&self) -> Result<Arc<Store>, StoreError> {
        if *self.failed.borrow() {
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
