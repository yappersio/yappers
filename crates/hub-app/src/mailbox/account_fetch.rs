//! One account owner connects current slots and runs the bounded existing receiver.
//! Setup and receive share admission, time and wire bytes; no scheduler starts here.
use super::{
    connections::AccountMailboxConnections,
    fetch::{FetchError, FetchIssue, FetchIssueKind, FetchReport, FetchStop, MAX_FETCH_ITEMS},
    receive::{ReceiveClock, RepositoryFetchReceiver},
    resources::store_turn_deadline,
};
use hub_core::{ids::AccountId, mailbox::ids::StoreId};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::IrohEndpoint;
use std::sync::Arc;
use tokio::time::{Instant, timeout_at};
mod replay;
#[cfg(test)]
mod tests;

/// Control, account evidence and committed projection revisions for receive bookkeeping.
pub(crate) type ReceiveSource = (u64, u64, Option<u64>);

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
    /// Local replay still has bounded work for a later account opportunity.
    pub replay_more: bool,
    /// Scoped retained-row/replay issues without private data.
    pub replay_issues: usize,
    /// Local held-ciphertext retry; absent when no deferred local work remains.
    pub retry_after_ms: Option<u64>,
    /// Earliest transient source retry, separate from local ciphertext replay.
    pub network_retry_after_ms: Option<u64>,
}
/// Endpoint-independent receive owner; resource admission remains shared across all owners.
pub struct AccountMailboxFetch {
    blocking_completion: Option<tokio::sync::watch::Receiver<()>>,
    app: Arc<crate::HubApp>,
    account: AccountId,
    device: Arc<DeviceKeyBundle>,
    receiver: Option<RepositoryFetchReceiver>,
    parked: super::parked::ParkedReplayCoordinator,
    receipts: super::receipts::ReceiptReplayCoordinator,
    parked_pending: bool,
    receipts_pending: bool,
    format_pending: bool,
    format_first: bool,
    keys_pending: bool,
    last_keys: Option<(u64, u64)>,
    binding_source: Option<ReceiveSource>,
    binding_after: Option<hub_store::mailbox::control::ReceiveBindingCursor>,
}
impl AccountMailboxFetch {
    pub(crate) fn register_poll_handle(
        &self,
        handle: crate::mailbox_poll_runtime::MailboxPollHandle,
    ) -> Result<(), FetchError> {
        *self
            .app
            .mailbox_resources
            .get(self.account)?
            .fetch_wake
            .lock()
            .map_err(|_| FetchError::Poisoned)? = Some(handle);
        Ok(())
    }
    pub(crate) async fn settle_blocking(&self) -> Result<(), FetchError> {
        if let Some(mut completion) = self.blocking_completion.clone() {
            let _ = completion.changed().await;
        }
        Ok(())
    }
    pub(crate) fn foreground(&self) -> bool {
        self.app
            .mailbox_foreground
            .load(std::sync::atomic::Ordering::Acquire)
    }
    /// Captures existing unlocked credentials without reading storage or doing I/O.
    pub fn new(app: Arc<crate::HubApp>, account: AccountId, device: Arc<DeviceKeyBundle>) -> Self {
        Self {
            blocking_completion: None,
            app,
            account,
            device,
            receiver: None,
            parked: super::parked::ParkedReplayCoordinator::new(account),
            receipts: super::receipts::ReceiptReplayCoordinator::new(account),
            parked_pending: true,
            receipts_pending: true,
            format_pending: true,
            format_first: false,
            keys_pending: true,
            last_keys: None,
            binding_source: None,
            binding_after: None,
        }
    }
    /// Runs one explicit wake/foreground/desktop-backstop opportunity. No caller
    /// can expand its ten seconds, one MiB or 64-item allowance through setup.
    pub async fn opportunity(
        &mut self,
        endpoint: &IrohEndpoint,
        fetch_network: bool,
    ) -> Result<AccountFetchReport, FetchError> {
        let resources = self.app.mailbox_resources.get(self.account)?;
        let mut opportunity = resources.fetch.begin_wait().await?;
        self.blocking_completion = Some(opportunity.lease().completion());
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
        let store = self.app.shared_store();
        let account = self.account;
        let endpoint_id = *endpoint.id().as_bytes();
        let maintenance = Arc::clone(&resources);
        let lease = opportunity.lease();
        // A checkpoint may commit after an earlier repair saw no view at this evidence revision.
        let projection = self
            .app
            .network_route_changes
            .published(self.account)
            .map(|(_, receipt)| receipt.generation());
        let binding_source = self.binding_source;
        let binding_after = self.binding_after;
        let load = tokio::task::spawn_blocking(move || {
            let (_permit, _lease) = (permit, lease);
            let result = (|| {
                let identity = store
                    .local_identity()?
                    .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
                if identity.account_id() != account
                    || identity.iroh_endpoint_id().as_bytes() != &endpoint_id
                {
                    return Err(hub_store::mailbox::MailboxError::StateChanged);
                }
                let maintenance_issues = maintenance
                    .maintenance
                    .lock()
                    .map_err(|_| hub_store::mailbox::MailboxError::StateChanged)?
                    .turn(&store, account, now)?;
                let keys = (
                    store.mailbox().own_control_revision(account)?,
                    store.account_views().evidence_revision(account)?,
                );
                let source = (keys.0, keys.1, projection);
                let bindings = if binding_source != Some(source) || binding_after.is_some() {
                    store.mailbox().repair_receive_bindings(
                        account,
                        if binding_source == Some(source) {
                            binding_after
                        } else {
                            None
                        },
                    )?
                } else {
                    hub_store::mailbox::control::ReceiveBindingRepair::default()
                };
                Ok::<_, hub_store::mailbox::MailboxError>((
                    identity,
                    store.mailbox().owned_store_headers(account)?,
                    keys,
                    maintenance_issues,
                    bindings,
                    source,
                ))
            })();
            drop(store);
            result
        });
        let (
            identity,
            headers,
            keys,
            (maintenance_issues, maintenance_more),
            bindings,
            binding_source,
        ) = timeout_at(opportunity.deadline(), load)
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(|_| FetchError::Poisoned)??;
        self.binding_source = Some(binding_source);
        self.binding_after = bindings.after;
        self.keys_pending |= bindings.changed;
        if self.receiver.is_none() {
            let weak = Arc::downgrade(&self.app);
            let clock: ReceiveClock = Arc::new(move || {
                weak.upgrade().map(|app| {
                    app.message_clock()
                        .now_ms(hub_core::time::unix_now_ms_saturating())
                })
            });
            self.receiver = Some(RepositoryFetchReceiver::new(
                Arc::clone(&self.app),
                account,
                Arc::clone(&self.device),
                Vec::new(),
                clock,
            )?);
        }
        let selected = if fetch_network {
            let mut sources = Vec::new();
            for service in &headers.stores {
                let control = self
                    .app
                    .store()
                    .mailbox()
                    .store_control(self.account, *service)?
                    .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
                let roster = control.roster.decode()?;
                if roster.ext.closed == Some(true) {
                    let own = hub_crypto::mailbox::slot_id(
                        self.device
                            .derive_mailbox_slot(*service, roster.allocation)
                            .map_err(hub_store::mailbox::MailboxError::from)?
                            .public_key(),
                        *service,
                    )
                    .map_err(hub_store::mailbox::MailboxError::from)?;
                    if !roster
                        .slots
                        .as_slice()
                        .iter()
                        .any(|slot| slot.decode().is_ok_and(|slot| slot.slot == own))
                    {
                        continue;
                    }
                }
                if roster.ext.closed != Some(true) {
                    sources.push(*service);
                    continue;
                }
                let mailbox = self.app.store().mailbox();
                let (device, revision) = (self.device.device_id(), roster.revision);
                if mailbox.closed_mailbox_read(self.account, device, *service, revision)? {
                    continue;
                }
                // MC-7: a closed store that never answered is dialed no more once every copy
                // it held has expired.
                if mailbox.closed_mailbox_read_expired(
                    self.account,
                    device,
                    *service,
                    revision,
                    now,
                )? {
                    mailbox.finish_closed_mailbox_read(self.account, device, *service, revision)?;
                    continue;
                }
                sources.push(*service);
            }
            resources.fetch_stores(&sources)?
        } else {
            Vec::new()
        };
        let mut result = AccountFetchReport {
            selected: selected.clone(),
            connected: 0,
            fetch: None,
            setup_issues: Vec::new(),
            header_issues: headers.issues,
            replay_more: maintenance_more || bindings.after.is_some(),
            replay_issues: maintenance_issues + bindings.issues,
            retry_after_ms: None,
            network_retry_after_ms: None,
        };
        if self.last_keys != Some(keys) {
            self.parked_pending = true;
            self.receipts_pending = true;
            self.keys_pending = true;
        }
        self.last_keys = Some(keys);
        self.replay_startup(&mut opportunity, &mut result).await?;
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
                    until,
                    &mut opportunity,
                    endpoint,
                    source,
                    None,
                    advanced,
                    &mut OsEntropy,
                ),
            )
            .await
            .unwrap_or(Err(FetchError::Deadline))
            {
                Ok(mut reader) => {
                    let roster = self
                        .app
                        .store()
                        .mailbox()
                        .store_control(self.account, source)?
                        .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?
                        .roster
                        .decode()?;
                    // Applying the root-closed roster atomically clears slot push
                    // registrations. No independent preference write is needed.
                    if roster.ext.closed == Some(true)
                        && reader
                            .republish_roster(&mut opportunity, &mut OsEntropy)
                            .await
                            .is_err()
                    {
                        continue;
                    }
                    readers.push(reader);
                }
                Err(error) => {
                    if let Some(delay) = error.network_retry_after_ms() {
                        result.network_retry_after_ms = Some(
                            result
                                .network_retry_after_ms
                                .map_or(delay, |old| old.min(delay)),
                        );
                    }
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
            }
        }
        result.connected = readers.len();
        if !readers.is_empty() {
            let receiver = self.receiver.as_mut().ok_or(FetchError::Poisoned)?;
            result.fetch = Some(
                resources
                    .fetch
                    .continue_opportunity(&mut opportunity, &readers, receiver, &mut OsEntropy)
                    .await?,
            );
        }
        self.replay_quarantine(&mut opportunity, &mut result)
            .await?;
        for reader in &readers {
            let service = super::fetch::FetchTransport::store_id(reader);
            let roster = self
                .app
                .store()
                .mailbox()
                .store_control(self.account, service)?
                .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?
                .roster
                .decode()?;
            if roster.ext.closed == Some(true)
                && opportunity
                    .final_mailbox_empty(reader.reader())
                    .await
                    .unwrap_or(false)
            {
                self.app.store().mailbox().finish_closed_mailbox_read(
                    self.account,
                    self.device.device_id(),
                    service,
                    roster.revision,
                )?;
            }
        }
        let report = result.fetch.get_or_insert_with(FetchReport::empty);
        report.items = MAX_FETCH_ITEMS - opportunity.remaining().0;
        report.charged_bytes = opportunity.charged_bytes();
        if Instant::now() >= opportunity.deadline() {
            report.stop = FetchStop::Deadline;
        } else if opportunity.remaining().0 == 0 {
            report.stop = FetchStop::Items;
        } else if opportunity.remaining().1 == 0 {
            report.stop = FetchStop::Bytes;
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
