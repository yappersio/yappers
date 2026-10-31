//! One account mailbox continuation shares the existing retry owner's lifetime and resources.
//! It never reseals R, invents packet identity, enrolls services or starts another runtime.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use crate::{
    HubApp,
    mailbox::{
        fetch::FetchError,
        requests::{
            eligibility,
            network::{RequestNetwork, RequestNetworkError},
        },
    },
};
use hub_core::ids::{AccountId, IrohEndpointId};
use hub_crypto::DeviceKeyBundle;
use hub_net::IrohEndpoint;
use hub_store::mailbox::requests::RequestOutboxCursor;
use std::{sync::Arc, time::Duration};
use tokio::time::{Instant, timeout_at};
mod selection;

/// Actual current endpoint owner, independent of the existence of any peer route.
pub(super) struct MailboxRetryOwner {
    /// Local account selected by the durable identity marker.
    pub(super) account: AccountId,
    /// Already unlocked current device; no root material enters this worker.
    pub(super) device: Arc<DeviceKeyBundle>,
}

/// Disposable fair scan position; account replacement starts a new scan.
#[derive(Default)]
pub(super) struct MailboxRetryCursor {
    account: Option<AccountId>,
    after: Option<RequestOutboxCursor>,
    more_requests: bool,
    phase: Phase,
    root_setup_after: Option<Instant>,
}

#[derive(Default)]
enum Phase {
    #[default]
    Requests,
    Sends,
    Incoming,
}

/// Scheduler observations only; no receipt, packet status or custody is fabricated.
pub(super) struct MailboxResumeReport {
    /// Another bounded page or neighbor may progress on the next owner turn.
    pub(super) more: bool,
    /// Next persisted retry delay measured against the current corrected clock.
    pub(super) retry_in: Option<Duration>,
    /// Scoped setup/transport failure; other retry work continues.
    pub(super) issue: Option<RequestNetworkError>,
}

impl MailboxRetryCursor {
    /// Runs one request/send/foreground phase inside a single ten-second owner turn.
    pub(super) async fn resume(
        mut self,
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        account: AccountId,
        device: Arc<DeviceKeyBundle>,
    ) -> (Self, MailboxResumeReport) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let phase = std::mem::take(&mut self.phase);
        self.phase = match phase {
            Phase::Requests => Phase::Sends,
            Phase::Sends => Phase::Incoming,
            Phase::Incoming => Phase::Requests,
        };
        let result = timeout_at(deadline, async {
            match phase {
                Phase::Requests => {
                    let mut report = self.turn(&app, &endpoint, account, &device).await?;
                    report.more = true;
                    Ok(report)
                }
                Phase::Sends => {
                    let delay = app
                        .complete_mailbox_sends(&endpoint, account, Arc::clone(&device))
                        .await
                        .unwrap_or(Some(Duration::from_secs(30)));
                    Ok(MailboxResumeReport {
                        more: true,
                        retry_in: delay,
                        issue: None,
                    })
                }
                Phase::Incoming => {
                    let maintenance_more =
                        crate::mailbox::maintenance::run(&app, account, deadline).await?;
                    let delay = match app
                        .complete_incoming_controls(&endpoint, account, Arc::clone(&device))
                        .await
                    {
                        Ok(completed) if completed.pending => Some(Duration::from_secs(5)),
                        Ok(_) => None,
                        Err(crate::mailbox::requests::ControlError::Busy) => {
                            Some(Duration::from_secs(5))
                        }
                        Err(_) => Some(Duration::from_secs(30)),
                    };
                    let mut delay = delay;
                    if self.root_setup_after.is_none_or(|at| at <= Instant::now()) {
                        match crate::mailbox::enrollment::resume_foreground(
                            app.as_ref(),
                            &endpoint,
                            account,
                            &device,
                        )
                        .await
                        {
                            Ok(()) => self.root_setup_after = None,
                            Err(_) => {
                                self.root_setup_after =
                                    Some(Instant::now() + Duration::from_secs(30));
                                delay = Some(delay.map_or(Duration::from_secs(30), |old| {
                                    old.min(Duration::from_secs(30))
                                }));
                            }
                        }
                    }
                    if !self.more_requests {
                        self.after = None;
                    }
                    Ok(MailboxResumeReport {
                        more: self.more_requests || maintenance_more,
                        retry_in: delay,
                        issue: None,
                    })
                }
            }
        })
        .await;
        let report = match result {
            Ok(Ok(report)) => report,
            failed => MailboxResumeReport {
                more: false,
                retry_in: Some(Duration::from_secs(30)),
                issue: Some(match failed {
                    Ok(Err(error)) => error,
                    _ => FetchError::Deadline.into(),
                }),
            },
        };
        (self, report)
    }

    async fn turn(
        &mut self,
        app: &Arc<HubApp>,
        endpoint: &IrohEndpoint,
        account: AccountId,
        device: &Arc<DeviceKeyBundle>,
    ) -> Result<MailboxResumeReport, RequestNetworkError> {
        if self.account != Some(account) {
            self.account = Some(account);
            self.after = None;
            self.more_requests = false;
        }
        let resources = app.mailbox_resources.get(account)?;
        let until = tokio::time::Instant::now() + crate::mailbox::fetch::MAX_FETCH_TIME;
        let permit = timeout_at(until, Arc::clone(&resources.setup).acquire_owned())
            .await
            .map_err(|_| FetchError::Busy)?
            .map_err(|_| FetchError::Poisoned)?;
        let store = app.shared_store();
        let (id, generation, remote, after) = (
            device.device_id(),
            device.generation(),
            IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
            self.after,
        );
        let now_ms = app
            .message_clock()
            .now_ms(hub_core::time::unix_now_ms_saturating());
        let selected = timeout_at(
            until,
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                selection::select(&store, account, id, generation, remote, after, now_ms)
            }),
        )
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(|_| RequestNetworkError::Worker)??;
        self.after = selected.after;
        // An exhausted scan waits for the next external opportunity instead of wrapping forever.
        self.more_requests = selected.more && selected.after.is_some();
        let mut next = selected.retry_at_ms;
        if let Some(request) = selected.request {
            let opportunity = resources.fetch.begin_until(until).await?;
            let now_ms = app
                .message_clock()
                .now_ms(hub_core::time::unix_now_ms_saturating());
            let network = RequestNetwork {
                store: app.shared_store(),
                resources,
                sender: &app.mailbox_request_sender,
                endpoint,
                catalog: app.mailbox_catalog()?,
                live_body: None,
            };
            let report = network
                .opportunity_admitted(request, now_ms, opportunity)
                .await?;
            if let Some(at) = report.next_retry_at_ms {
                next = Some(next.map_or(at, |old| old.min(at)));
            }
        }
        let now_ms = app
            .message_clock()
            .now_ms(hub_core::time::unix_now_ms_saturating());
        Ok(MailboxResumeReport {
            more: selected.more,
            retry_in: next.map(|at| Duration::from_millis(at.saturating_sub(now_ms))),
            issue: None,
        })
    }
}
