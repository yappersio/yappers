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
    root_setup_failures: u8,
    setup_recovery: u64,
    #[cfg(test)]
    turns: TurnCounts,
}

#[cfg(test)]
#[derive(Default)]
struct TurnCounts {
    requests: u32,
    sends: u32,
    incoming: u32,
    cleanup: u32,
}

#[derive(Default, Clone, Copy)]
enum Phase {
    #[default]
    Requests,
    Sends,
    Incoming,
}

/// Why the scheduler starts one mailbox turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MailboxTurn {
    /// The normal Requests, Sends, Incoming cycle.
    Cycle,
    /// Only one retention cleanup page is left to run.
    Cleanup,
}

/// Scheduler observations only; no receipt, packet status or custody is fabricated.
pub(super) struct MailboxResumeReport {
    /// Another bounded cycle turn may progress on the next owner turn.
    pub(super) more: bool,
    /// Set when this turn advanced retention cleanup; the value says pages are left.
    pub(super) cleanup: Option<bool>,
    /// Next persisted retry delay measured against the current corrected clock.
    pub(super) retry_in: Option<Duration>,
    /// Scoped setup/transport failure; other retry work continues.
    pub(super) issue: Option<RequestNetworkError>,
}

impl MailboxRetryCursor {
    /// Runs one explicit scheduler turn inside a single ten-second owner turn.
    pub(super) async fn resume(
        mut self,
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        account: AccountId,
        device: Arc<DeviceKeyBundle>,
        turn: MailboxTurn,
    ) -> (Self, MailboxResumeReport) {
        if let Ok(resources) = app.mailbox_resources.get(account) {
            let recovery = resources
                .setup_recovery
                .load(std::sync::atomic::Ordering::Acquire);
            if self.setup_recovery != recovery {
                self.setup_recovery = recovery;
                self.root_setup_after = None;
                self.root_setup_failures = 0;
            }
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut setup_started = false;
        let phase = match turn {
            MailboxTurn::Cycle => {
                let phase = std::mem::take(&mut self.phase);
                self.phase = match phase {
                    Phase::Requests => Phase::Sends,
                    Phase::Sends => Phase::Incoming,
                    Phase::Incoming => Phase::Requests,
                };
                Some(phase)
            }
            MailboxTurn::Cleanup => None,
        };
        let cleanup_touched = matches!(phase, None | Some(Phase::Incoming));
        #[cfg(test)]
        match (turn, &phase) {
            (MailboxTurn::Cleanup, _) => self.turns.cleanup += 1,
            (_, Some(Phase::Requests)) => self.turns.requests += 1,
            (_, Some(Phase::Sends)) => self.turns.sends += 1,
            (_, Some(Phase::Incoming)) => self.turns.incoming += 1,
            (MailboxTurn::Cycle, None) => {}
        }
        let result = timeout_at(deadline, async {
            match phase {
                None => {
                    let maintenance_more =
                        crate::mailbox::maintenance::run(&app, account, deadline).await?;
                    Ok(MailboxResumeReport {
                        more: false,
                        cleanup: Some(maintenance_more),
                        retry_in: None,
                        issue: None,
                    })
                }
                Some(Phase::Requests) => {
                    let mut report = self.turn(&app, &endpoint, account, &device).await?;
                    report.more = true;
                    Ok(report)
                }
                Some(Phase::Sends) => {
                    let delay = app
                        .complete_mailbox_sends(&endpoint, account, Arc::clone(&device))
                        .await
                        .unwrap_or(Some(Duration::from_secs(30)));
                    Ok(MailboxResumeReport {
                        more: true,
                        cleanup: None,
                        retry_in: delay,
                        issue: None,
                    })
                }
                Some(Phase::Incoming) => {
                    let maintenance_more =
                        crate::mailbox::maintenance::run(&app, account, deadline).await?;
                    let delay = match app
                        .complete_incoming_controls(&endpoint, account, Arc::clone(&device))
                        .await
                    {
                        Ok(completed) if completed.pending => Some(Duration::from_secs(5)),
                        Ok(completed) => completed.retry_at_ms.map(|at| {
                            let now = app
                                .message_clock()
                                .now_ms(hub_core::time::unix_now_ms_saturating());
                            Duration::from_millis(at.saturating_sub(now))
                        }),
                        Err(crate::mailbox::requests::ControlError::Busy) => {
                            Some(Duration::from_secs(5))
                        }
                        Err(_) => Some(Duration::from_secs(30)),
                    };
                    let mut delay = delay;
                    if self.root_setup_after.is_none_or(|at| at <= Instant::now()) {
                        setup_started = true;
                        match crate::mailbox::enrollment::resume_foreground(
                            app.as_ref(),
                            &endpoint,
                            account,
                            &device,
                        )
                        .await
                        {
                            Ok(()) => {
                                self.root_setup_after = None;
                                self.root_setup_failures = 0;
                            }
                            Err(error) => {
                                tracing::debug!(%error, "foreground mailbox setup remains pending");
                                let retry = self.defer_root_setup();
                                delay = Some(delay.map_or(retry, |old| old.min(retry)));
                            }
                        }
                    }
                    if !self.more_requests {
                        self.after = None;
                    }
                    Ok(MailboxResumeReport {
                        more: self.more_requests,
                        cleanup: Some(maintenance_more),
                        retry_in: delay,
                        issue: None,
                    })
                }
            }
        })
        .await;
        let report = match result {
            Ok(Ok(report)) => report,
            failed => {
                let retry = setup_started.then(|| self.defer_root_setup());
                MailboxResumeReport {
                    more: false,
                    cleanup: cleanup_touched.then_some(false),
                    retry_in: retry.or(Some(Duration::from_secs(30))),
                    issue: Some(match failed {
                        Ok(Err(error)) => error,
                        _ => FetchError::Deadline.into(),
                    }),
                }
            }
        };
        (self, report)
    }

    fn defer_root_setup(&mut self) -> Duration {
        self.root_setup_failures = self.root_setup_failures.saturating_add(1);
        let retry = root_setup_delay(self.root_setup_failures);
        self.root_setup_after = Some(Instant::now() + retry);
        retry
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
        // The Requests arm forces the cycle continuation; a page left is kept
        // in more_requests for the Incoming turn to report.
        Ok(MailboxResumeReport {
            more: false,
            cleanup: None,
            retry_in: next.map(|at| Duration::from_millis(at.saturating_sub(now_ms))),
            issue: None,
        })
    }
}

/// The most a failed foreground setup waits before it tries again.
const ROOT_SETUP_MAX_DELAY: Duration = Duration::from_secs(30 * 60);

/// MC-4: a failed setup backs off from 30 s, doubling up to [`ROOT_SETUP_MAX_DELAY`], and keeps
/// trying at that pace: it never stops until a recovery signal re-arms it.
fn root_setup_delay(failures: u8) -> Duration {
    Duration::from_secs(30 * (1_u64 << failures.saturating_sub(1).min(6))).min(ROOT_SETUP_MAX_DELAY)
}

#[cfg(test)]
mod tests {
    use super::*;
    mod maintenance;
    mod paired;
    #[test]
    fn root_setup_failures_back_off_to_a_cap_and_keep_trying() {
        let delays = (1..=u8::MAX).map(root_setup_delay).collect::<Vec<_>>();
        assert_eq!(delays.first(), Some(&Duration::from_secs(30)));
        assert!(delays.windows(2).all(|pair| pair.first() <= pair.get(1)));
        assert!(delays.iter().all(|delay| *delay <= ROOT_SETUP_MAX_DELAY));
        assert_eq!(delays.last(), Some(&ROOT_SETUP_MAX_DELAY));
    }
}
