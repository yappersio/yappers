//! One current own-history operation shares the account lease and bounded disk lane.
//! No source resealing, polling, signup or recipient wake is performed here.
use super::{
    connections::AccountMailboxConnections,
    fetch::{FetchError, FetchOpportunity},
    resources::AccountResources,
    send::{
        SendOpportunity, SendWork,
        attempt::{ContactObservation, PreparedOwnAttempt},
        materialize::{MaterializeError, own_history},
        next_work,
    },
};
use hub_core::mailbox::{error::ErrorReply, ids::CopyId, ops::FrameKind};
use hub_crypto::DeviceKeyBundle;
use hub_net::{IrohEndpoint, mailbox_catalog::MailboxCatalog, protocols::mailbox::ClientError};
use hub_store::mailbox::{MailboxError, send_intent::SendKey};
use std::sync::Arc;
use tokio::time::{Instant, timeout_at};
#[cfg(test)]
mod tests;

/// Existing resources borrowed for one finite owner operation.
pub(crate) struct OwnSendRuntime<'a> {
    /// Current application database.
    pub(crate) store: Arc<hub_store::Store>,
    /// Existing active device, never its account root signer.
    pub(crate) device: Arc<DeviceKeyBundle>,
    /// Shared account single-flight and disk/setup limits.
    pub(crate) resources: Arc<AccountResources>,
    /// Existing account endpoint and privacy policy.
    pub(crate) endpoint: &'a IrohEndpoint,
    /// Explicit configured service pins/candidates.
    pub(crate) catalog: Arc<MailboxCatalog>,
}
/// Local observation only; own custody never reports contact Sent/Delivered/Read.
pub(crate) struct OwnSendReport {
    /// Exact authenticated commitment observed during this operation.
    pub(crate) committed: bool,
    /// Store refusal asks the existing owner to reconcile control state.
    pub(crate) reconcile: bool,
    /// Current due index after the operation, or no further automatic work.
    pub(crate) due_at_ms: Option<u64>,
    /// Exact copy touched; absent when no network work was due.
    pub(crate) copy: Option<CopyId>,
}
/// Scoped owner work failure; original material and deadlines remain durable.
#[derive(Debug, thiserror::Error)]
pub(crate) enum OwnSendError {
    /// Shared admission, trusted setup or current slot operation failed.
    #[error(transparent)]
    Fetch(#[from] Box<FetchError>),
    /// Current repository or exact source changed.
    #[error(transparent)]
    Repository(#[from] MailboxError),
    /// Complete frozen author material is not available yet.
    #[error(transparent)]
    Materialize(#[from] Box<MaterializeError>),
}
impl From<FetchError> for OwnSendError {
    fn from(error: FetchError) -> Self {
        Self::Fetch(Box::new(error))
    }
}
impl From<MaterializeError> for OwnSendError {
    fn from(error: MaterializeError) -> Self {
        Self::Materialize(Box::new(error))
    }
}

impl OwnSendRuntime<'_> {
    /// Continues one admitted selection through at most one exact Put/Status.
    /// All detached writes retain both admitted lease and a bounded worker permit.
    pub(crate) async fn opportunity(
        &self,
        key: SendKey,
        now_ms: u64,
        mut opportunity: FetchOpportunity,
    ) -> Result<OwnSendReport, OwnSendError> {
        if opportunity.account() != key.account || !self.resources.fetch.owns(&opportunity) {
            return Err(FetchError::Identity.into());
        }
        if Instant::now() >= opportunity.deadline() {
            return Err(FetchError::Deadline.into());
        }
        let began = Instant::now();
        let permit = Arc::new(
            Arc::clone(&self.resources.setup)
                .try_acquire_owned()
                .map_err(|_| FetchError::Busy)?,
        );
        let endpoint = *self.endpoint.id().as_bytes();
        let initial = self
            .disk(&opportunity, &permit, move |store| {
                let identity = store
                    .local_identity()
                    .map_err(MailboxError::from)?
                    .ok_or(MailboxError::StateChanged)?;
                if identity.account_id() != key.account
                    || identity.iroh_endpoint_id().as_bytes() != &endpoint
                {
                    return Err(MailboxError::StateChanged);
                }
                store
                    .mailbox()
                    .load_send(key)?
                    .ok_or(MailboxError::NotFound)
            })
            .await?;
        if key.kind != hub_core::mailbox::copy::InnerKind::OWN_HISTORY
            || initial.row.peer != key.account
        {
            return Err(FetchError::Identity.into());
        }
        let mut row = initial.row;
        if row.inner_hash.is_some() {
            row = self
                .disk(&opportunity, &permit, move |store| {
                    super::send::epochs::refresh(store, key, now_ms)
                })
                .await?;
        }
        let facts = facts_for(advanced(now_ms, began));
        if super::send::work_state(&row)?.0 == super::send::Hard::Terminal {
            return report(&row, false, None, facts.now_ms);
        }
        if facts.now_ms >= hub_store::mailbox::send_intent::send_deadline(&row) {
            row = self
                .disk(&opportunity, &permit, move |store| {
                    let next = super::send::expire(&row, facts.now_ms)?;
                    store.mailbox().transition_send(key, row.generation, &next)
                })
                .await?;
            return report(&row, false, None, facts.now_ms);
        }
        let work = next_work(&row, facts)?;
        if work
            .iter()
            .any(|action| matches!(action, SendWork::Materialize | SendWork::RefreshTicket))
        {
            let device = Arc::clone(&self.device);
            let catalog = Arc::clone(&self.catalog);
            self.disk(&opportunity, &permit, move |store| {
                own_history(
                    store,
                    &device,
                    key,
                    |service| catalog.pin(service).map(|pin| pin.service_key()),
                    facts.now_ms,
                )
            })
            .await?;
            row = self
                .disk(&opportunity, &permit, move |store| {
                    store
                        .mailbox()
                        .load_send(key)?
                        .map(|intent| intent.row)
                        .ok_or(MailboxError::NotFound)
                })
                .await?;
        }
        let facts = facts_for(advanced(now_ms, began));
        let work = next_work(&row, facts)?.into_iter().find(|work| {
            matches!(
                work,
                SendWork::Put(_) | SendWork::Status(_) | SendWork::StatusVariant { .. }
            )
        });
        let Some(work) = work else {
            return report(&row, false, None, facts.now_ms);
        };
        let device = Arc::clone(&self.device);
        let attempt = self
            .disk(&opportunity, &permit, move |store| {
                PreparedOwnAttempt::prepare(
                    store,
                    &device,
                    key,
                    work,
                    facts,
                    facts.now_ms.saturating_add(30_000),
                )
            })
            .await?;
        let attempt = Arc::new(attempt);
        let connections = AccountMailboxConnections::with_account_resources(
            key.account,
            Arc::clone(&self.store),
            Arc::clone(&self.device),
            Arc::clone(&self.catalog),
            &self.resources,
            false,
        );
        let slot = connections
            .connect_configured_slot(
                opportunity.deadline(),
                &mut opportunity,
                self.endpoint,
                attempt.store_id(),
                None,
                advanced(now_ms, began),
                &mut hub_crypto::OsEntropy,
            )
            .await?;
        let check = Arc::clone(&attempt);
        let device = Arc::clone(&self.device);
        self.disk(&opportunity, &permit, move |store| {
            check.recheck(store, &device)
        })
        .await?;
        let result = attempt
            .transmit(&slot, &mut opportunity, &mut hub_crypto::OsEntropy)
            .await;
        let now = advanced(now_ms, began);
        let copy = Some(attempt.copy_id());
        match result {
            Ok(observation) => {
                let row = self
                    .disk(&opportunity, &permit, move |store| {
                        attempt.observe(store, observation, now)
                    })
                    .await?;
                report(
                    &row,
                    observation == ContactObservation::Committed,
                    copy,
                    now,
                )
            }
            Err(FetchError::Client(ClientError::Refused {
                code,
                retry_after_ms,
                current_revision,
                unsupported_kind,
            })) => {
                let error = ErrorReply {
                    code,
                    retry_after_ms,
                    current_revision,
                    unsupported_kind,
                    ext: Default::default(),
                };
                let refusal = self
                    .disk(&opportunity, &permit, move |store| {
                        attempt.refuse(store, &error, now, 30_000)
                    })
                    .await?;
                let mut result = report(&refusal.row, false, copy, now)?;
                result.reconcile = refusal.reconcile.is_some();
                Ok(result)
            }
            Err(FetchError::Client(ClientError::Unsupported)) => {
                let error = ErrorReply {
                    code: hub_core::mailbox::error::ErrorCode::UNSUPPORTED,
                    retry_after_ms: 0,
                    current_revision: 0,
                    unsupported_kind: if matches!(work, SendWork::Put(_)) {
                        FrameKind::PUT
                    } else {
                        FrameKind::STATUS
                    },
                    ext: Default::default(),
                };
                let refusal = self
                    .disk(&opportunity, &permit, move |store| {
                        attempt.refuse(store, &error, now, 30_000)
                    })
                    .await?;
                let mut result = report(&refusal.row, false, copy, now)?;
                result.reconcile = refusal.reconcile.is_some();
                Ok(result)
            }
            Err(error) => Err(error.into()),
        }
    }
    async fn disk<T: Send + 'static, E: Into<OwnSendError> + Send + 'static>(
        &self,
        opportunity: &FetchOpportunity,
        permit: &Arc<tokio::sync::OwnedSemaphorePermit>,
        work: impl FnOnce(&hub_store::Store) -> Result<T, E> + Send + 'static,
    ) -> Result<T, OwnSendError> {
        let permit = Arc::clone(permit);
        let lease = opportunity.lease();
        let store = Arc::clone(&self.store);
        let job = tokio::task::spawn_blocking(move || {
            let (_permit, _lease) = (permit, lease);
            work(&store)
        });
        timeout_at(opportunity.deadline(), job)
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(|_| FetchError::Poisoned)?
            .map_err(Into::into)
    }
}
fn facts_for(now_ms: u64) -> SendOpportunity {
    SendOpportunity {
        now_ms,
        live_link: false,
        live_started_at_ms: None,
        authority_ready: 3,
    }
}
fn advanced(now: u64, began: Instant) -> u64 {
    now.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX))
}
fn report(
    row: &hub_core::mailbox::storage_types::client_send::ClientSendRow,
    committed: bool,
    copy: Option<CopyId>,
    now_ms: u64,
) -> Result<OwnSendReport, OwnSendError> {
    let actions = next_work(row, facts_for(now_ms))?;
    let due_at_ms = actions
        .into_iter()
        .map(|work| match work {
            SendWork::WaitUntil(at) => at,
            _ => now_ms,
        })
        .min();
    Ok(OwnSendReport {
        committed,
        reconcile: false,
        due_at_ms,
        copy,
    })
}
