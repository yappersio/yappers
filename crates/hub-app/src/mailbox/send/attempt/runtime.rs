//! Bounded worker/network ownership for one exact current contact operation.
//! Admitted disk work retains its permit when an async owner is canceled.
use super::super::{
    Reconcile,
    connection::{ContactConnectError, ContactConnection},
};
use super::*;
mod io;
#[cfg(test)]
mod scripted;
use hub_core::mailbox::{
    error::{ErrorCode, ErrorReply},
    ops::FrameKind,
    storage_types::client_send::DeliveryProgress,
};
use hub_crypto::EntropySource;
use hub_net::{IrohEndpoint, mailbox_catalog::MailboxCatalog, protocols::mailbox::MailboxClient};
use std::sync::Arc;
use tokio::{
    sync::Semaphore,
    time::{Instant, timeout_at},
};

/// Existing account transport/worker resources, borrowed by one foreground or retry turn.
/// The caller retains contact consent, source authority and live-delivery ownership.
pub struct ContactAttemptRuntime<'a> {
    #[cfg(test)]
    pub(crate) scripted: Option<scripted::Hook>,
    /// Original account single-flight and deadline retained by every admitted disk job.
    pub admission: &'a crate::mailbox::fetch::FetchOpportunity,
    /// Existing application database; no transaction crosses an await.
    pub store: Arc<hub_store::Store>,
    /// Existing active author device; never a root/recovery key.
    pub device: Arc<DeviceKeyBundle>,
    /// Shared bounded account setup lane, also held by detached blocking work.
    pub blocking: Arc<Semaphore>,
    /// Existing pooled current protocol client.
    pub client: &'a MailboxClient,
    /// Existing account endpoint; no new listener or endpoint is opened.
    pub endpoint: &'a IrohEndpoint,
    /// Explicit installed service trust, independent of carried capabilities.
    pub catalog: &'a MailboxCatalog,
    /// The account's failing copies, which pace each copy's next attempt.
    pub backoff: &'a super::backoff::SendBackoff,
}
/// Actual committed result for one attempted identity; custody is distinct from delivery.
pub struct ContactAttemptReport {
    /// Monotonic visible progress read from the committed send row.
    pub progress: DeliveryProgress,
    /// Exact identity attempted, including when a retained epoch won.
    pub copy: CopyId,
    /// Understood custody observation, absent for explicit store refusal.
    pub observation: Option<ContactObservation>,
    /// Scoped owner/ticket/format work requested by a store refusal.
    pub reconcile: Option<Reconcile>,
}
/// A failed turn leaves its previously committed uncertainty available for Status.
#[derive(Debug, thiserror::Error)]
pub enum ContactAttemptError {
    /// Current local row, identity or device source changed or is unavailable.
    #[error(transparent)]
    Repository(#[from] MailboxError),
    /// Configured service setup could not complete under the original deadline.
    #[error(transparent)]
    Connection(#[from] Box<ContactConnectError>),
    /// Current operation could not return a bound understood result.
    #[error(transparent)]
    Client(#[from] Box<ClientError>),
    /// Caller-owned finite allowance ended without extending the original copy.
    #[error("contact mailbox attempt deadline elapsed")]
    Deadline,
    /// Shared worker lane ended or an admitted blocking task failed.
    #[error("contact mailbox worker is unavailable")]
    Worker,
    /// Fresh nonzero request identity generation failed.
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
}
impl ContactAttemptRuntime<'_> {
    /// Performs one already authorized reducer action. The original deadline
    /// covers preparation, Describe/dial, source recheck and transmission. The
    /// caller serializes its delivery owner and supplies verified publication
    /// readiness/live hedge facts; this operation creates no continuation timer.
    pub async fn run(
        &self,
        key: SendKey,
        work: SendWork,
        facts: SendOpportunity,
        deadline: Instant,
    ) -> Result<ContactAttemptReport, ContactAttemptError> {
        if self.admission.account() != key.account || deadline > self.admission.deadline() {
            return Err(ContactAttemptError::Deadline);
        }
        let began = Instant::now();
        let device = Arc::clone(&self.device);
        let retry = facts.now_ms.saturating_add(self.retry_delay_ms(key));
        let prepared = self
            .disk(deadline, move |store| {
                PreparedContactAttempt::prepare(store, &device, key, work, facts, retry)
            })
            .await?;
        let prepared = Arc::new(prepared);
        let access = self
            .disk(deadline, move |store| {
                store
                    .mailbox()
                    .load_ticket(
                        key.account,
                        store
                            .mailbox()
                            .load_send(key)?
                            .ok_or(MailboxError::NotFound)?
                            .row
                            .peer,
                    )?
                    .map(|ticket| ticket.mailbox_access())
                    .transpose()
                    .map(Option::flatten)
            })
            .await?;
        let scoped = access
            .as_ref()
            .map(|access| self.catalog.with_peer_access(access))
            .transpose()
            .map_err(|_| ContactAttemptError::Worker)?;
        let connection = ContactConnection::connect(
            self.client,
            self.endpoint,
            scoped.as_ref().unwrap_or(self.catalog),
            prepared.ticket().clone(),
            facts.now_ms,
            deadline,
        )
        .await
        .map_err(|error| ContactAttemptError::Connection(Box::new(error)));
        let result = match connection {
            Ok(connection) => {
                self.execute(prepared, &connection, facts, deadline, began)
                    .await
            }
            Err(error) => Err(error),
        };
        Box::pin(self.settle(key, &result, facts.now_ms, deadline)).await;
        result
    }
    /// How long a lost result of `key`'s next attempt waits, in milliseconds.
    fn retry_delay_ms(&self, key: SendKey) -> u64 {
        u64::try_from(self.backoff.retry_delay(key).as_millis()).unwrap_or(u64::MAX)
    }
    /// Books `key`'s attempt: a stored copy starts afresh; one that stored nothing counts a
    /// failure, and one whose message already reached its recipient and has failed for
    /// [`super::backoff::SOFT_PROTECTION_GIVE_UP_MS`] ends its optional protection as
    /// incomplete instead of retrying for good.
    pub(super) async fn settle(
        &self,
        key: SendKey,
        result: &Result<ContactAttemptReport, ContactAttemptError>,
        now_ms: u64,
        deadline: Instant,
    ) {
        if matches!(result, Ok(report) if report.observation == Some(ContactObservation::Committed))
        {
            self.backoff.settled(key);
            return;
        }
        let run = self.backoff.failed(key, now_ms);
        if now_ms.saturating_sub(run.since_ms) < super::backoff::SOFT_PROTECTION_GIVE_UP_MS {
            return;
        }
        let ended = self
            .disk(deadline, move |store| {
                let Some(intent) = store.mailbox().load_send(key)? else {
                    return Ok(true);
                };
                let Some(next) = super::super::give_up_protection(&intent.row) else {
                    return Ok(false);
                };
                store
                    .mailbox()
                    .transition_send(key, intent.row.generation, &next)?;
                Ok(true)
            })
            .await;
        if matches!(ended, Ok(true)) {
            self.backoff.settled(key);
            tracing::info!(
                failures = run.count,
                "mailbox copy: still not stored after a day; its delivered message's protection ends incomplete"
            );
        }
    }
    /// Runs an admitted local effect; detached work keeps the original account lease.
    pub(crate) async fn disk<T: Send + 'static>(
        &self,
        deadline: Instant,
        work: impl FnOnce(&hub_store::Store) -> MailboxResult<T> + Send + 'static,
    ) -> Result<T, ContactAttemptError> {
        let permit = timeout_at(deadline, Arc::clone(&self.blocking).acquire_owned())
            .await
            .map_err(|_| ContactAttemptError::Deadline)?
            .map_err(|_| ContactAttemptError::Worker)?;
        let store = Arc::clone(&self.store);
        let lease = self.admission.lease();
        #[cfg(test)]
        if self.scripted.is_some() {
            let (_permit, _lease) = (permit, lease);
            return work(&store).map_err(Into::into);
        }
        timeout_at(
            deadline,
            tokio::task::spawn_blocking(move || {
                let (_permit, _lease) = (permit, lease);
                work(&store)
            }),
        )
        .await
        .map_err(|_| ContactAttemptError::Deadline)?
        .map_err(|_| ContactAttemptError::Worker)?
        .map_err(Into::into)
    }
}
