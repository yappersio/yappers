//! Production disk/crypto adapter for one finite mailbox fetch opportunity.
//! The existing application owns the store, device and delivery locks; no runtime is created.

mod consent;
mod decision;
#[cfg(test)]
mod parity_tests;
#[cfg(test)]
mod pending_consent_tests;
mod postcommit;
mod processing;
mod quarantine;
#[cfg(test)]
mod terminal_tests;
pub use hub_store::mailbox::quarantine::QuarantineTrigger;
pub(crate) use processing::classify_packet;
pub use quarantine::{QuarantineRetryIssue, QuarantineRetryReport, QuarantineRetryStop};

use super::fetch::{FetchLease, FetchReceiver, ReceivePlan};
use hub_core::{
    codec::CanonicalBytes,
    ids::AccountId,
    mailbox::{
        copy::Copy,
        ids::{CopyId, StoreId},
        inbox::AckEntry,
    },
};
use hub_crypto::DeviceKeyBundle;
use hub_store::mailbox::{MailboxError, MailboxResult};
use std::sync::Arc;
use tokio::sync::Semaphore;

/// Corrected application message-clock time. Missing samples defer local work.
pub type ReceiveClock = Arc<dyn Fn() -> Option<u64> + Send + Sync>;

/// Account-bound repository receiver. All blocking jobs retain both the bounded
/// CPU lane and account FetchLease after cancellation of their async waiter.
pub struct RepositoryFetchReceiver {
    app: Arc<crate::HubApp>,
    account: AccountId,
    device: Arc<DeviceKeyBundle>,
    retained: Arc<Vec<Arc<DeviceKeyBundle>>>,
    clock: ReceiveClock,
    cpu: Arc<Semaphore>,
    quarantine: quarantine::RetryCursors,
    #[cfg(test)]
    blocking_hook: Option<Arc<dyn Fn() + Send + Sync>>,
}
impl RepositoryFetchReceiver {
    /// Uses the existing application and unlocked current device. Retained keys
    /// are bounded to 32 and may only open this same device/generation's slots.
    pub fn new(
        app: Arc<crate::HubApp>,
        account: AccountId,
        device: Arc<DeviceKeyBundle>,
        retained: Vec<Arc<DeviceKeyBundle>>,
        clock: ReceiveClock,
    ) -> MailboxResult<Self> {
        if retained.len() > 32
            || retained.iter().any(|key| {
                key.device_id() != device.device_id() || key.generation() != device.generation()
            })
        {
            return Err(MailboxError::InvalidInput("retained local device keys"));
        }
        let identity = app
            .store()
            .local_identity()?
            .ok_or(MailboxError::PendingAuthority)?;
        if identity.account_id() != account
            || identity.device_id() != device.device_id()
            || identity.device_generation() != device.generation()
        {
            return Err(MailboxError::StateChanged);
        }
        Ok(Self {
            app,
            account,
            device,
            retained: Arc::new(retained),
            clock,
            cpu: Arc::new(Semaphore::new(1)),
            quarantine: Default::default(),
            #[cfg(test)]
            blocking_hook: None,
        })
    }
    /// Account whose held identities and ACK work this adapter may mutate.
    pub const fn account(&self) -> AccountId {
        self.account
    }
    async fn receive_observed(
        &mut self,
        store: StoreId,
        copy: CanonicalBytes<Copy, 278762>,
        lease: FetchLease,
        observed_at: Option<u64>,
    ) -> MailboxResult<()> {
        let now = (self.clock)().ok_or(MailboxError::InvalidInput("receive clock unavailable"))?;
        let observed_at = observed_at.unwrap_or(now);
        if observed_at > now {
            return Err(MailboxError::InvalidInput(
                "receive observation is in the future",
            ));
        }
        let device = Arc::clone(&self.device);
        let retained = Arc::clone(&self.retained);
        let app = Arc::clone(&self.app);
        let failure_copy = copy.clone();
        let action = self
            .blocking(lease.clone(), move |_db, account| {
                let action = processing::receive(
                    &app,
                    account,
                    &device,
                    &retained,
                    store,
                    copy,
                    processing::ReceiveTimes { observed_at, now },
                )?;
                postcommit::ordinary(&app, account, &action, now);
                Ok(action)
            })
            .await?;
        if let processing::Action::Own(prepared) = action {
            let guard = match prepared.delete_target() {
                Some(target) => {
                    let Some(lock) = self.app.delivery_lock(target) else {
                        self.blocking(lease, move |db, account| {
                            processing::quarantine(
                                db,
                                account,
                                store,
                                &failure_copy,
                                now,
                                MailboxError::StateChanged,
                            )?;
                            Ok(())
                        })
                        .await?;
                        return Ok(());
                    };
                    Some(lock.lock_owned().await)
                }
                None => None,
            };
            // The owned delivery guard moves into the job. A timed-out caller
            // cannot allow a concurrent send while this durable delete completes.
            let app = Arc::clone(&self.app);
            self.blocking(lease, move |db, account| {
                let _guard = guard;
                match db.mailbox().commit_own_history(*prepared) {
                    Ok(result) => postcommit::own(&app, account, &result),
                    Err(error) => {
                        processing::quarantine(db, account, store, &failure_copy, now, error)?;
                    }
                }
                Ok(())
            })
            .await?;
        }
        Ok(())
    }
    async fn blocking<T: Send + 'static>(
        &self,
        lease: FetchLease,
        work: impl FnOnce(&hub_store::Store, AccountId) -> MailboxResult<T> + Send + 'static,
    ) -> MailboxResult<T> {
        let permit = Arc::clone(&self.cpu)
            .acquire_owned()
            .await
            .map_err(|_| MailboxError::StateChanged)?;
        let app = Arc::clone(&self.app);
        let account = self.account;
        #[cfg(test)]
        let hook = self.blocking_hook.clone();
        tokio::task::spawn_blocking(move || {
            let (_lease, _permit) = (lease, permit);
            #[cfg(test)]
            if let Some(hook) = hook {
                hook();
            }
            work(app.store(), account)
        })
        .await
        .map_err(|_| MailboxError::StateChanged)?
    }
}

impl FetchReceiver for RepositoryFetchReceiver {
    async fn store_unsupported(
        &mut self,
        store: StoreId,
        lease: FetchLease,
    ) -> MailboxResult<bool> {
        self.blocking(lease, move |db, account| {
            db.mailbox().fetch_evidence_blocked(account, store, None)
        })
        .await
    }
    async fn plan(
        &mut self,
        store: StoreId,
        ids: Vec<CopyId>,
        lease: FetchLease,
    ) -> MailboxResult<ReceivePlan> {
        let device = self.device.device_id();
        self.blocking(lease, move |db, account| {
            let mut plan = db.mailbox().plan_receive(account, store, &ids)?;
            if let Some(check) = db.mailbox().mailbox_check(account, store)?
                && check.device == device
                && let Some(copy) = check.copy
            {
                let id = copy.decode()?.header.decode()?.copy_id;
                if ids.contains(&id) {
                    plan.missing.retain(|missing| *missing != id);
                    plan.acknowledgements
                        .push(CanonicalBytes::from_value(&AckEntry {
                            copy_id: id,
                            disposition: hub_core::mailbox::inbox::AckDisposition::REJECTED,
                            ext: Default::default(),
                        })?);
                }
            }
            Ok(ReceivePlan {
                missing: plan.missing,
                acknowledgements: plan.acknowledgements,
                can_get: plan.can_get,
            })
        })
        .await
    }
    async fn receive(
        &mut self,
        store: StoreId,
        copy: CanonicalBytes<Copy, 278762>,
        lease: FetchLease,
    ) -> MailboxResult<()> {
        self.receive_observed(store, copy, lease, None).await
    }
    async fn retain_unknown(
        &mut self,
        store: StoreId,
        copy: Option<CopyId>,
        frame: Vec<u8>,
        lease: FetchLease,
    ) -> MailboxResult<()> {
        let now = (self.clock)().ok_or(MailboxError::InvalidInput("receive clock unavailable"))?;
        self.blocking(lease, move |db, account| {
            db.mailbox()
                .retain_fetch_evidence(account, store, copy, &frame, now)
        })
        .await
    }
    async fn acknowledged(
        &mut self,
        store: StoreId,
        entries: Vec<CanonicalBytes<AckEntry, 99>>,
        lease: FetchLease,
    ) -> MailboxResult<()> {
        self.blocking(lease, move |db, account| {
            db.mailbox()
                .acknowledge_entries(account, store, &entries)
                .map(|_| ())
        })
        .await
    }
    async fn checkpoint(
        &mut self,
        store: StoreId,
        after_seq: u64,
        more: bool,
        lease: FetchLease,
    ) -> MailboxResult<()> {
        self.blocking(lease, move |db, account| {
            db.mailbox()
                .checkpoint_fetch(account, store, after_seq, more)
        })
        .await
    }
}
