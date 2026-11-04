//! One finite public-request pass uses configured pinned services and frozen copies.
//! Account admission starts before dial and survives detached result commits.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::eligibility::destination as selected;
use super::*;
use crate::mailbox::{
    fetch::{FetchError, FetchOpportunity},
    resources::{AccountResources, store_turn_deadline},
};
use hub_core::mailbox::storage_types::client_request::{RequestDeliveryState, RequestIntentPhase};
use hub_net::{
    IrohEndpoint, IrohEndpointAddr, mailbox_catalog::MailboxCatalog,
    mailbox_probe::verify_probe_description, protocols::mailbox::ClientError,
};
use tokio::time::{Instant, timeout_at};

/// Existing runtime resources borrowed by one request opportunity; no runtime is created.
pub(crate) struct RequestNetwork<'a> {
    /// Shared application database with exact creator-owned intents.
    pub(crate) store: Arc<hub_store::Store>,
    /// Shared account lease, connection pool and bounded disk lane.
    pub(crate) resources: Arc<AccountResources>,
    /// Global application request-send allowance.
    pub(crate) sender: &'a RequestSendCoordinator,
    /// Existing active account endpoint and privacy policy.
    pub(crate) endpoint: &'a IrohEndpoint,
    /// Explicit installed/user-approved service trust, independent of R.
    pub(crate) catalog: Arc<MailboxCatalog>,
}

/// Public request custody observation; it has no recipient acceptance or read meaning.
pub(crate) struct RequestNetworkReport {
    /// At least one selected service has a durable result for the frozen request.
    pub(crate) committed: bool,
    /// Some originally selected destination still needs a later existing opportunity.
    pub(crate) pending: bool,
    /// Earliest automatic retry, in corrected Unix milliseconds; foreground-only states have none.
    pub(crate) next_retry_at_ms: Option<u64>,
}

/// Finite local/setup failure; already frozen request data remains retryable.
#[derive(Debug, thiserror::Error)]
pub enum RequestNetworkError {
    /// Original shared account capacity/deadline or bounded setup failed.
    #[error(transparent)]
    Fetch(#[from] Box<FetchError>),
    /// Exact immutable intent/copy or durable retry metadata failed.
    #[error(transparent)]
    Repository(#[from] hub_store::mailbox::MailboxError),
    /// Exact canonical source metadata is malformed or unsupported.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// The exact request operation could not complete in this opportunity.
    #[error(transparent)]
    Send(#[from] Box<RequestSendError>),
    /// A configured source could not be authenticated on its current endpoint.
    #[error(transparent)]
    Client(#[from] ClientError),
    /// Bounded blocking work failed.
    #[error("request network worker failed")]
    Worker,
}
impl From<FetchError> for RequestNetworkError {
    fn from(error: FetchError) -> Self {
        Self::Fetch(Box::new(error))
    }
}
impl From<RequestSendError> for RequestNetworkError {
    fn from(error: RequestSendError) -> Self {
        Self::Send(Box::new(error))
    }
}
struct ConnectedRequest {
    transport: PinnedRequestTransport,
    _trust: hub_net::AttemptRelayTrust,
}
impl RequestNetwork<'_> {
    /// Continues the creator scan under its original account lease, deadline and byte allowance.
    pub(crate) async fn opportunity_admitted(
        &self,
        request: [u8; 16],
        now_ms: u64,
        mut opportunity: FetchOpportunity,
    ) -> Result<RequestNetworkReport, RequestNetworkError> {
        let began = Instant::now();
        let account = opportunity.account();
        let permit = Arc::new(
            Arc::clone(&self.resources.setup)
                .try_acquire_owned()
                .map_err(|_| FetchError::Busy)?,
        );
        let endpoint = self.endpoint.id();
        let (row, live_destinations, discovery) = self
            .disk(&opportunity, &permit, move |store| {
                let identity = store
                    .local_identity()?
                    .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
                if identity.account_id() != account
                    || identity.iroh_endpoint_id().as_bytes() != endpoint.as_bytes()
                {
                    return Err(hub_store::mailbox::MailboxError::StateChanged);
                }
                let row = store
                    .mailbox()
                    .request_intent(account, request)
                    .and_then(|row| row.ok_or(hub_store::mailbox::MailboxError::NotFound))?;
                let certificate = hub_crypto::mailbox::verify_live_request_signature(
                    &row.request.decode()?,
                    row.peer,
                )
                .map_err(hub_store::mailbox::MailboxError::from)?;
                if certificate.device_id != identity.device_id()
                    || certificate.device_generation != identity.device_generation()
                {
                    return Err(hub_store::mailbox::MailboxError::StateChanged);
                }
                if store.account_block(account, row.peer)?.is_some() {
                    return Err(hub_store::mailbox::MailboxError::StateChanged);
                }
                let destinations = crate::delivery_retry::current_peer_delivery_candidates(
                    store, account, row.peer, now_ms,
                )
                .unwrap_or_else(|error| {
                    tracing::debug!(?error, "live request destinations remain unavailable");
                    Vec::new()
                })
                .into_iter()
                .map(|c| c.destination)
                .collect::<Vec<_>>();
                let discovery = store.mailbox().request_discovery(account, row.peer)?;
                Ok((row, destinations, discovery))
            })
            .await?;
        let scoped = discovery
            .map(|discovery| {
                let discovery = discovery.decode()?;
                let Some(mailbox) = discovery.ext.mailbox else {
                    return Ok(None);
                };
                let access = hub_crypto::mailbox::verify_peer_mailbox_access(
                    discovery.account_id,
                    &mailbox.bootstrap.decode()?,
                    &mailbox.authority.decode()?,
                )
                .map_err(hub_store::mailbox::MailboxError::from)?;
                self.catalog
                    .with_peer_access(&access)
                    .map(Some)
                    .map_err(|_| hub_store::mailbox::MailboxError::PendingAuthority)
            })
            .transpose()?
            .flatten();
        let catalog = scoped.as_ref().unwrap_or(&self.catalog);
        let mut report = RequestNetworkReport {
            committed: false,
            pending: false,
            next_retry_at_ms: None,
        };
        if !matches!(
            row.phase,
            RequestIntentPhase::OPEN | RequestIntentPhase::COMPLETE
        ) || advanced(now_ms, began) >= row.not_after
        {
            return Ok(report);
        }
        let body = hub_core::friend::FriendRequestBody {
            request: row.request.clone(),
            ext: Default::default(),
        };
        let mut live = tokio::task::JoinSet::new();
        if !live_destinations.is_empty() {
            let endpoint = self.endpoint.clone();
            let lease = opportunity.lease();
            let deadline = opportunity.deadline();
            live.spawn(async move {
                let _lease = lease;
                for (index, destination) in live_destinations.iter().enumerate() {
                    let Ok(until) = store_turn_deadline(deadline, live_destinations.len() - index)
                    else {
                        break;
                    };
                    // One exact R, sequential failover, one original account deadline.
                    // Clean EOF proves only staging; it creates no sender/UI evidence.
                    let result = timeout_at(
                        until,
                        hub_net::FriendRequestClient::new().send_request(
                            &endpoint,
                            destination.clone(),
                            &body,
                        ),
                    )
                    .await;
                    let completed = matches!(result, Ok(Ok(())));
                    tracing::debug!(
                        ?result,
                        index,
                        completed,
                        "live request device attempt completed"
                    );
                    if completed {
                        break;
                    }
                }
            });
        }
        let stores = row
            .ext
            .bootstrap
            .iter()
            .flat_map(|bootstrap| bootstrap.entries.as_slice())
            .map(|entry| entry.decode().map(|entry| entry.store_id))
            .collect::<Result<Vec<_>, _>>()?;
        for (index, source) in stores.iter().copied().enumerate() {
            let destination = selected(&row, source)?;
            if destination.committed {
                report.committed = true;
                continue;
            }
            if !destination.retryable || destination.retry_at_ms > advanced(now_ms, began) {
                report.pending = true;
                if destination.retryable {
                    schedule(&mut report, destination.retry_at_ms, row.not_after);
                }
                continue;
            }
            let end =
                store_turn_deadline(opportunity.deadline(), stores.len().saturating_sub(index))?;
            let connected = self
                .connect(catalog, &mut opportunity, source, now_ms, began, end)
                .await;
            match connected {
                Ok(connected) => {
                    let result = timeout_at(
                        end,
                        self.sender.opportunity_admitted(
                            Arc::clone(&self.store),
                            request,
                            &connected.transport,
                            advanced(now_ms, began),
                            &mut hub_crypto::OsEntropy,
                            &opportunity,
                        ),
                    )
                    .await
                    .unwrap_or(Err(RequestSendError::Deadline));
                    match result {
                        Ok(RequestSendTurn::Committed) => report.committed = true,
                        Ok(turn) => {
                            report.pending = true;
                            if matches!(turn, RequestSendTurn::Retry) {
                                schedule(
                                    &mut report,
                                    advanced(now_ms, began).saturating_add(30_000),
                                    row.not_after,
                                );
                            }
                        }
                        Err(error) => {
                            report.pending = true;
                            tracing::debug!(?error, "request copy remains pending at this source");
                            let copy = destination.copy;
                            let retry = advanced(now_ms, began).saturating_add(30_000);
                            schedule(&mut report, retry, row.not_after);
                            self.disk(&opportunity, &permit, move |store| {
                                store.mailbox().record_request_result(
                                    account,
                                    request,
                                    source,
                                    copy,
                                    RequestDeliveryState::RETRY,
                                    retry,
                                )
                            })
                            .await?;
                        }
                    }
                }
                Err(error) => {
                    report.pending = true;
                    tracing::debug!(?error, "request source connection remains pending");
                    let copy = destination.copy;
                    let retry = advanced(now_ms, began).saturating_add(30_000);
                    schedule(&mut report, retry, row.not_after);
                    self.disk(&opportunity, &permit, move |store| {
                        store.mailbox().record_request_result(
                            account,
                            request,
                            source,
                            copy,
                            RequestDeliveryState::RETRY,
                            retry,
                        )
                    })
                    .await?;
                }
            }
        }
        while live.join_next().await.is_some() {}
        if row.destinations.is_empty() {
            report.pending = true;
            let retry = advanced(now_ms, began).saturating_add(30_000);
            schedule(&mut report, retry, row.not_after);
            self.disk(&opportunity, &permit, move |store| {
                store
                    .mailbox()
                    .defer_direct_request(account, request, retry)
            })
            .await?;
        }
        Ok(report)
    }

    async fn connect(
        &self,
        catalog: &MailboxCatalog,
        opportunity: &mut FetchOpportunity,
        source: StoreId,
        now: u64,
        began: Instant,
        deadline: Instant,
    ) -> Result<ConnectedRequest, RequestNetworkError> {
        let configured = catalog.route(source).ok_or(FetchError::Identity)?;
        let mut last = None;
        for (index, candidate) in configured.endpoints().iter().enumerate() {
            let candidate_deadline =
                store_turn_deadline(deadline, configured.endpoints().len().saturating_sub(index))?;
            let mut destination = IrohEndpointAddr::new(*candidate);
            for relay in configured.trusted_relays() {
                destination = destination.with_relay_url(relay.clone());
            }
            let trust = hub_net::trust_relays_for_attempt(
                self.endpoint.id(),
                *candidate,
                configured.trusted_relays().iter().cloned(),
            );
            let result = timeout_at(candidate_deadline, async {
                let session = self
                    .resources
                    .client
                    .connect(self.endpoint, destination)
                    .await?;
                let mut id = [0; 16];
                hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut id)
                    .map_err(|_| ClientError::RequestIdentity)?;
                let reply = opportunity.describe(&session, id).await?;
                let route = verify_probe_description(
                    configured.pin(),
                    *session.binding().remote_endpoint(),
                    &reply,
                    advanced(now, began),
                )
                .map_err(|_| ClientError::Authentication)?;
                Ok::<_, RequestNetworkError>(PinnedRequestTransport::new(
                    session,
                    route.introduction(),
                    configured.pin().service_key(),
                    advanced(now, began),
                )?)
            })
            .await;
            match result {
                Ok(Ok(transport)) => {
                    return Ok(ConnectedRequest {
                        transport,
                        _trust: trust,
                    });
                }
                Ok(Err(error)) => last = Some(error),
                Err(_) => last = Some(FetchError::Deadline.into()),
            }
        }
        Err(last.unwrap_or_else(|| FetchError::Identity.into()))
    }

    async fn disk<T: Send + 'static>(
        &self,
        opportunity: &FetchOpportunity,
        permit: &Arc<tokio::sync::OwnedSemaphorePermit>,
        work: impl FnOnce(&hub_store::Store) -> Result<T, hub_store::mailbox::MailboxError>
        + Send
        + 'static,
    ) -> Result<T, RequestNetworkError> {
        let permit = Arc::clone(permit);
        let lease = opportunity.lease();
        let store = Arc::clone(&self.store);
        timeout_at(
            opportunity.deadline(),
            tokio::task::spawn_blocking(move || {
                let (_permit, _lease) = (permit, lease);
                work(&store)
            }),
        )
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(|_| RequestNetworkError::Worker)?
        .map_err(Into::into)
    }
}
fn advanced(now: u64, began: Instant) -> u64 {
    now.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX))
}
fn schedule(report: &mut RequestNetworkReport, retry: u64, deadline: u64) {
    if retry < deadline {
        report.next_retry_at_ms = Some(report.next_retry_at_ms.map_or(retry, |old| old.min(retry)));
    }
}
