//! One account owner connects current slots and runs the bounded existing receiver.
//! Setup and receive share admission, time and wire bytes; no scheduler starts here.
use super::{
    connections::AccountMailboxConnections,
    fetch::{FetchError, FetchIssue, FetchIssueKind, FetchReport},
    receive::{ReceiveClock, RepositoryFetchReceiver},
    resources::store_turn_deadline,
};
use hub_core::{ids::AccountId, mailbox::ids::StoreId};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::IrohEndpoint;
use std::sync::Arc;
use tokio::time::{Instant, timeout_at};

/// Account opportunity observations; setup never implies recipient persistence.
pub struct AccountFetchReport {
    /// One/two selected current or retained services, independent of dial success.
    pub selected: Vec<StoreId>,
    /// Current slot readers connected inside this same opportunity.
    pub connected: usize,
    /// Actual Pending/Get/ACK work, absent when no reader was established.
    pub fetch: Option<FetchReport>,
    /// Scoped source failures, without private packet/key details.
    pub setup_issues: Vec<FetchIssue>,
    /// Corrupt/extra scalar routing keys observed without suppressing valid sources.
    pub header_issues: usize,
}
/// Endpoint-independent receive owner; resource admission remains shared across all owners.
pub struct AccountMailboxFetch {
    app: Arc<crate::HubApp>,
    account: AccountId,
    device: Arc<DeviceKeyBundle>,
    receiver: Option<RepositoryFetchReceiver>,
}
impl AccountMailboxFetch {
    /// Captures existing unlocked credentials without reading storage or doing I/O.
    pub fn new(app: Arc<crate::HubApp>, account: AccountId, device: Arc<DeviceKeyBundle>) -> Self {
        Self {
            app,
            account,
            device,
            receiver: None,
        }
    }
    /// Runs one explicit wake/foreground/desktop-backstop opportunity. No caller
    /// can expand its ten seconds, one MiB or 64-item allowance through setup.
    pub async fn opportunity(
        &mut self,
        endpoint: &IrohEndpoint,
    ) -> Result<AccountFetchReport, FetchError> {
        let resources = self.app.mailbox_resources.get(self.account)?;
        let mut opportunity = resources.fetch.begin()?;
        let began = Instant::now();
        let now = self
            .app
            .message_clock()
            .now_ms(hub_core::time::unix_now_ms_saturating());
        let catalog = self.app.mailbox_catalog()?;
        let permit = timeout_at(
            opportunity.deadline(),
            Arc::clone(&resources.setup).acquire_owned(),
        )
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(|_| FetchError::Poisoned)?;
        let (app, device, account, previous) = (
            Arc::clone(&self.app),
            Arc::clone(&self.device),
            self.account,
            self.receiver.take(),
        );
        let endpoint_id = *endpoint.id().as_bytes();
        let lease = opportunity.lease();
        let load = tokio::task::spawn_blocking(move || {
            let (_permit, _lease) = (permit, lease);
            let identity = app
                .store()
                .local_identity()?
                .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
            if identity.account_id() != account
                || identity.iroh_endpoint_id().as_bytes() != &endpoint_id
            {
                return Err(hub_store::mailbox::MailboxError::StateChanged);
            }
            let receiver = match previous {
                Some(receiver) => receiver,
                None => {
                    let weak = Arc::downgrade(&app);
                    let clock: ReceiveClock = Arc::new(move || {
                        weak.upgrade().map(|app| {
                            app.message_clock()
                                .now_ms(hub_core::time::unix_now_ms_saturating())
                        })
                    });
                    RepositoryFetchReceiver::new(
                        Arc::clone(&app),
                        account,
                        device,
                        Vec::new(),
                        clock,
                    )?
                }
            };
            Ok::<_, hub_store::mailbox::MailboxError>((
                identity,
                app.store().mailbox().owned_store_headers(account)?,
                receiver,
            ))
        });
        let (identity, headers, receiver) = timeout_at(opportunity.deadline(), load)
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(|_| FetchError::Poisoned)??;
        self.receiver = Some(receiver);
        let selected = resources.fetch_stores(&headers.stores)?;
        let mut result = AccountFetchReport {
            selected: selected.clone(),
            connected: 0,
            fetch: None,
            setup_issues: Vec::new(),
            header_issues: headers.issues,
        };
        let connections = AccountMailboxConnections::with_account_resources(
            self.account,
            self.app.shared_store(),
            Arc::clone(&self.device),
            catalog,
            &resources,
            false,
        );
        let mut readers = Vec::new();
        // Reserve half of the remaining original opportunity for actual body/ACK work.
        let setup_end = Instant::now()
            + opportunity
                .deadline()
                .saturating_duration_since(Instant::now())
                / 2;
        for (index, source) in selected.iter().copied().enumerate() {
            let until = match store_turn_deadline(setup_end, selected.len().saturating_sub(index)) {
                Ok(until) => until,
                Err(_) => {
                    result.setup_issues.push(FetchIssue {
                        store: source,
                        kind: FetchIssueKind::Unavailable,
                    });
                    continue;
                }
            };
            let advanced =
                now.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
            match timeout_at(
                until,
                connections.connect_configured_slot(
                    &mut opportunity,
                    endpoint,
                    source,
                    None,
                    advanced,
                    &mut OsEntropy,
                ),
            )
            .await
            {
                Ok(Ok(reader)) => readers.push(reader),
                Ok(Err(error)) => {
                    if matches!(error, FetchError::ControlFenced) {
                        // A source refusal is only a repair hint. The root recovery
                        // owner independently verifies gathered signed state before effects.
                        self.app.request_root_reconcile_restore(identity);
                    }
                    result.setup_issues.push(FetchIssue {
                        store: source,
                        kind: setup_issue(error)?,
                    });
                }
                Err(_) => result.setup_issues.push(FetchIssue {
                    store: source,
                    kind: FetchIssueKind::Unavailable,
                }),
            }
        }
        result.connected = readers.len();
        if !readers.is_empty() {
            let receiver = self.receiver.as_mut().ok_or(FetchError::Poisoned)?;
            result.fetch = Some(
                resources
                    .fetch
                    .opportunity_with(opportunity, &readers, receiver, &mut OsEntropy)
                    .await?,
            );
        }
        Ok(result)
    }
}

fn setup_issue(error: FetchError) -> Result<FetchIssueKind, FetchError> {
    use hub_core::codec::CanonicalWireError;
    use hub_store::mailbox::MailboxError;
    match error {
        error @ (FetchError::Repository(MailboxError::Store(_) | MailboxError::StateChanged)
        | FetchError::Poisoned
        | FetchError::Entropy(_)) => Err(error),
        FetchError::Canonical(CanonicalWireError::Unknown(_))
        | FetchError::Client(
            hub_net::protocols::mailbox::ClientError::Unsupported
            | hub_net::protocols::mailbox::ClientError::Canonical(CanonicalWireError::Unknown(_)),
        )
        | FetchError::Repository(
            MailboxError::Unsupported(_) | MailboxError::Canonical(CanonicalWireError::Unknown(_)),
        ) => Ok(FetchIssueKind::Unsupported),
        FetchError::Repository(MailboxError::PendingAuthority)
        | FetchError::Client(_)
        | FetchError::Description(_)
        | FetchError::Identity
        | FetchError::ControlFenced
        | FetchError::Deadline => Ok(FetchIssueKind::Unavailable),
        FetchError::Budget | FetchError::Busy => Ok(FetchIssueKind::Capacity),
        _ => Ok(FetchIssueKind::Invalid),
    }
}
