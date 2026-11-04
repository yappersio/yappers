//! Foreground staged-control completion and semantic admission share one original account allowance.
//! Slot/public body custody never enters the contact projection before this verified handoff.
use super::*;
use crate::mailbox::requests::MailboxControlRequest;
use hub_core::mailbox::{
    request::TicketExchange,
    storage_types::client_ticket::{ClientControlJob, ClientControlKind},
};
use hub_store::mailbox::requests::{ControlClaimPage, ControlEventPage};

impl HubApp {
    pub(super) async fn complete_mailbox_turn(
        self: &Arc<Self>,
        endpoint: &IrohEndpoint,
        catalog: &MailboxCatalog,
        resources: &Arc<AccountResources>,
        opportunity: &FetchOpportunity,
        device: Arc<DeviceKeyBundle>,
    ) -> Result<ControlCompletion, ControlError> {
        let now = self
            .message_clock()
            .now_ms(hub_core::time::unix_now_ms_saturating());
        let claimed = self
            .claim_mailbox_control(resources, opportunity, endpoint, device, now)
            .await?;
        let mut report = ControlCompletion {
            pending: claimed.more,
            retry_at_ms: claimed.retry_at_ms,
            ..Default::default()
        };
        for job in claimed.jobs {
            let ticket_peer = (job.kind == ClientControlKind::TICKET_EXCHANGE).then_some(job.peer);
            let result = timeout_at(
                opportunity.deadline(),
                self.complete_mailbox_job(endpoint, catalog, opportunity, job),
            )
            .await;
            match result {
                Ok(Ok(ControlTurn::Installed)) => {
                    if let Some(peer) = ticket_peer {
                        self.notify_account_state_changed(opportunity.account());
                        self.signal_delivery_retry_for_new_work(opportunity.account(), peer);
                    }
                }
                Ok(Ok(ControlTurn::Expired)) => {}
                Ok(Ok(ControlTurn::Pending)) => report.pending = true,
                Ok(Err(error)) => {
                    report.pending = true;
                    tracing::debug!(%error, "one staged mailbox control remains pending");
                }
                Err(_) => {
                    report.pending = true;
                    return Ok(report);
                }
            }
        }
        let after = *resources
            .semantic_after
            .lock()
            .map_err(|_| ControlError::Busy)?;
        let page = self.semantic_page(resources, opportunity, after).await?;
        *resources
            .semantic_after
            .lock()
            .map_err(|_| ControlError::Busy)? = page.after;
        report.pending |= page.after.is_some();
        for event in page
            .events
            .into_iter()
            .filter(|event| !event.handled && event.kind == ClientControlKind::REQUEST)
        {
            if Instant::now() >= opportunity.deadline() {
                report.pending = true;
                break;
            }
            let now = self
                .message_clock()
                .now_ms(hub_core::time::unix_now_ms_saturating());
            match timeout_at(
                opportunity.deadline(),
                admit_verified_request(Arc::clone(self), event, now, opportunity.lease()),
            )
            .await
            {
                Ok(Ok(RequestAdmission::Published { .. })) => report.published += 1,
                Ok(Ok(
                    RequestAdmission::Blocked
                    | RequestAdmission::Rejected
                    | RequestAdmission::Deferred,
                )) => {}
                Ok(Err(error)) => {
                    report.pending = true;
                    tracing::debug!(%error, "verified request admission remains pending");
                }
                Err(_) => {
                    report.pending = true;
                    break;
                }
            }
        }
        Ok(report)
    }
    async fn claim_mailbox_control(
        &self,
        resources: &Arc<AccountResources>,
        opportunity: &FetchOpportunity,
        endpoint: &IrohEndpoint,
        device: Arc<DeviceKeyBundle>,
        now: u64,
    ) -> Result<ControlClaimPage, ControlError> {
        let permit = timeout_at(
            opportunity.deadline(),
            Arc::clone(&resources.setup).acquire_owned(),
        )
        .await
        .map_err(|_| ControlError::Busy)?
        .map_err(|_| ControlError::Busy)?;
        let (store, lease, account, endpoint) = (
            self.shared_store(),
            opportunity.lease(),
            opportunity.account(),
            *endpoint.id().as_bytes(),
        );
        timeout_at(
            opportunity.deadline(),
            tokio::task::spawn_blocking(move || {
                let (_permit, _lease) = (permit, lease);
                let identity = store.local_identity()?.ok_or(MailboxError::StateChanged)?;
                if identity.account_id() != account
                    || identity.iroh_endpoint_id().as_bytes() != &endpoint
                {
                    return Err(MailboxError::StateChanged);
                }
                store.mailbox().check_current_device(account, &device)?;
                store.mailbox().claim_control_due(account, now, 1)
            }),
        )
        .await
        .map_err(|_| ControlError::Busy)?
        .map_err(|_| ControlError::Blocking)?
        .map_err(Into::into)
    }
    async fn semantic_page(
        &self,
        resources: &Arc<AccountResources>,
        opportunity: &FetchOpportunity,
        after: Option<[u8; 50]>,
    ) -> Result<ControlEventPage, ControlError> {
        let permit = timeout_at(
            opportunity.deadline(),
            Arc::clone(&resources.setup).acquire_owned(),
        )
        .await
        .map_err(|_| ControlError::Busy)?
        .map_err(|_| ControlError::Busy)?;
        let (store, lease, account) = (
            self.shared_store(),
            opportunity.lease(),
            opportunity.account(),
        );
        timeout_at(
            opportunity.deadline(),
            tokio::task::spawn_blocking(move || {
                let (_permit, _lease) = (permit, lease);
                store.mailbox().control_events(account, after, 16)
            }),
        )
        .await
        .map_err(|_| ControlError::Busy)?
        .map_err(|_| ControlError::Blocking)?
        .map_err(Into::into)
    }
    async fn complete_mailbox_job(
        self: &Arc<Self>,
        endpoint: &IrohEndpoint,
        catalog: &MailboxCatalog,
        opportunity: &FetchOpportunity,
        job: ClientControlJob,
    ) -> Result<ControlTurn, ControlError> {
        let access = if job.kind == ClientControlKind::TICKET_EXCHANGE {
            let exchange =
                hub_core::codec::decode_canonical_body::<TicketExchange>(job.body.as_slice())?;
            exchange
                .ext
                .bootstrap
                .as_ref()
                .map(|bootstrap| {
                    hub_crypto::mailbox::verify_peer_mailbox_access(
                        exchange.sender,
                        &bootstrap.decode()?,
                        &exchange.authority.decode()?,
                    )
                    .map_err(hub_store::mailbox::MailboxError::from)
                })
                .transpose()?
        } else {
            let request =
                hub_core::codec::decode_canonical_body::<RequestPlain>(job.body.as_slice())?;
            Some(
                hub_crypto::mailbox::verify_peer_mailbox_access(
                    request.sender,
                    &request.sender_bootstrap.decode()?,
                    &request.authority.decode()?,
                )
                .map_err(hub_store::mailbox::MailboxError::from)?,
            )
        };
        let scoped = access
            .as_ref()
            .map(|access| catalog.with_peer_access(access))
            .transpose()
            .map_err(|_| ControlError::TrustBinding)?;
        let catalog = scoped.as_ref().unwrap_or(catalog);
        let now = self
            .message_clock()
            .now_ms(hub_core::time::unix_now_ms_saturating());
        let locator = if job.kind == ClientControlKind::REQUEST {
            let request =
                hub_core::codec::decode_canonical_body::<RequestPlain>(job.body.as_slice())?;
            let exact = CanonicalBytes::from_value(&FriendDiscovery {
                account_id: request.sender,
                name: request.name,
                bootstrap: request.sender_bootstrap,
                authority: request.authority,
                ext: Default::default(),
            })?;
            verify_discovery(job.account, exact, |store| {
                catalog.pin(store).map(|pin| pin.service_key())
            })
            .map_err(Box::new)?
            .discovery()?
            .authority
            .decode()?
        } else {
            hub_core::codec::decode_canonical_body::<TicketExchange>(job.body.as_slice())?
                .authority
                .decode()?
        };
        let admission = self
            .mailbox_acquisition
            .enter_fetch_until(opportunity, job.peer)
            .await?;
        let resources = self
            .mailbox_resources
            .get(job.account)
            .map_err(|_| ControlError::Busy)?;
        let began = Instant::now();
        let sources = super::super::super::discovery::sources(
            &resources.client,
            endpoint,
            catalog,
            &locator,
            now,
            began,
            opportunity.deadline(),
        )
        .await;
        self.mailbox_control
            .opportunity(
                self.shared_store(),
                MailboxControlRequest {
                    admission,
                    job,
                    now_ms: now.saturating_add(
                        u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX),
                    ),
                },
                &sources,
                |store| catalog.pin(store).map(|pin| pin.service_key()),
                &mut OsEntropy,
            )
            .await
    }
}
