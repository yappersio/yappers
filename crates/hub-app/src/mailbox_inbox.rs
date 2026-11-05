//! Current account receive ownership. The existing endpoint and shared account
//! resources carry one bounded opportunity; no leases or receipt-return Submit exist.
use crate::{
    HubApp,
    mailbox::{
        account_fetch::{AccountFetchReport, AccountMailboxFetch},
        fetch::{FetchError, FetchStop},
    },
};
use hub_core::ids::AccountId;
use hub_crypto::DeviceKeyBundle;
use hub_net::IrohEndpoint;
use std::sync::Arc;
use tokio::sync::Mutex;

/// Actual bounded work observations; storage acknowledgement is not delivery.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MailboxPollReport {
    /// Named services selected for this opportunity.
    pub stores_selected: u8,
    /// Current slot readers established within the setup allowance.
    pub stores_connected: u8,
    /// Store identities behind the bounded connection observation.
    pub selected_store_ids: [Option<hub_core::mailbox::ids::StoreId>; 2],
    /// Only services whose readers actually connected, in selected order.
    pub connected_store_ids: [Option<hub_core::mailbox::ids::StoreId>; 2],
    /// Services with scoped setup failures.
    pub setup_failed: u8,
    /// Distinct store/copy pairs examined, at most 64.
    pub items: u16,
    /// Complete charged application wire bytes, at most one MiB.
    pub charged_bytes: u32,
    /// Copy bodies handed to the durable category-specific receiver.
    pub bodies: u16,
    /// ACK entries confirmed and durably settled after local effects.
    pub acknowledged: u16,
    /// The original time, byte or item bound ended this opportunity.
    pub bounded_stop: bool,
    /// Source-local or malformed-header observations, without packet details.
    pub issues: u16,
    /// Earliest local held-ciphertext retry; this is not periodic phone polling.
    pub retry_after_ms: Option<u64>,
    /// Transient source failure; continued only by the bounded foreground series.
    pub network_retry_after_ms: Option<u64>,
}
impl MailboxPollReport {
    /// Projects counts without inventing message/receipt delivery from a body count.
    fn observed(result: &AccountFetchReport) -> Self {
        let fetch = result.fetch.as_ref();
        let mut selected = result.selected.iter().copied();
        let mut connected = result
            .selected
            .iter()
            .copied()
            .filter(|store| {
                !result
                    .setup_issues
                    .iter()
                    .any(|issue| issue.store == *store)
            })
            .take(result.connected);
        Self {
            selected_store_ids: [selected.next(), selected.next()],
            connected_store_ids: [connected.next(), connected.next()],
            stores_selected: u8::try_from(result.selected.len()).unwrap_or(u8::MAX),
            stores_connected: u8::try_from(result.connected).unwrap_or(u8::MAX),
            setup_failed: u8::try_from(result.setup_issues.len()).unwrap_or(u8::MAX),
            items: fetch.map_or(0, |report| u16::try_from(report.items).unwrap_or(u16::MAX)),
            charged_bytes: fetch.map_or(0, |report| {
                u32::try_from(report.charged_bytes).unwrap_or(u32::MAX)
            }),
            bodies: fetch.map_or(0, |report| u16::try_from(report.bodies).unwrap_or(u16::MAX)),
            acknowledged: fetch.map_or(0, |report| {
                u16::try_from(report.acknowledged).unwrap_or(u16::MAX)
            }),
            bounded_stop: result.replay_more
                || fetch.is_some_and(|report| report.stop != FetchStop::Idle),
            retry_after_ms: result.retry_after_ms,
            network_retry_after_ms: result
                .network_retry_after_ms
                .into_iter()
                .chain(fetch.and_then(|report| report.network_retry_after_ms))
                .min(),
            issues: u16::try_from(
                result
                    .header_issues
                    .saturating_add(result.replay_issues)
                    .saturating_add(result.setup_issues.len())
                    .saturating_add(fetch.map_or(0, |report| report.issues.len())),
            )
            .unwrap_or(u16::MAX),
        }
    }
}

/// Receive failures are scoped and retain the current repository/transport cause.
#[derive(Debug, thiserror::Error)]
pub enum MailboxInboxError {
    /// Another trigger already owns this account or receiver.
    #[error("mailbox receive opportunity is already active")]
    Busy,
    /// A current bounded setup/receive operation failed.
    #[error(transparent)]
    Fetch(#[from] Box<FetchError>),
}
impl From<FetchError> for MailboxInboxError {
    fn from(error: FetchError) -> Self {
        Self::Fetch(Box::new(error))
    }
}

/// One stable receiver owner, independent of mailbox placement and endpoint replacement.
pub struct MailboxInbox {
    receiver: Mutex<AccountMailboxFetch>,
}
impl MailboxInbox {
    pub(crate) async fn settle_blocking(&self) -> Result<(), MailboxInboxError> {
        self.receiver.lock().await.settle_blocking().await?;
        Ok(())
    }
    pub(crate) fn foreground(&self) -> bool {
        self.receiver
            .try_lock()
            .is_ok_and(|receiver| receiver.foreground())
    }
    pub(crate) fn register_poll_handle(
        &self,
        handle: crate::mailbox_poll_runtime::MailboxPollHandle,
    ) -> Result<(), MailboxInboxError> {
        let receiver = self
            .receiver
            .try_lock()
            .map_err(|_| MailboxInboxError::Busy)?;
        receiver.register_poll_handle(handle)?;
        Ok(())
    }
    /// Captures the existing account/device without a full governance load or network I/O.
    pub fn new(app: Arc<HubApp>, account: AccountId, device: Arc<DeviceKeyBundle>) -> Self {
        Self {
            receiver: Mutex::new(AccountMailboxFetch::new(app, account, device)),
        }
    }

    /// Performs exactly one shared 10-second/one-MiB/64-item account opportunity.
    /// A duplicate trigger does not queue another receive operation behind this one.
    pub async fn fetch(
        &self,
        endpoint: &IrohEndpoint,
    ) -> Result<MailboxPollReport, MailboxInboxError> {
        self.fetch_with(endpoint, true).await
    }
    /// Due held ciphertext uses the same receiver without periodic phone network traffic.
    pub(crate) async fn fetch_with(
        &self,
        endpoint: &IrohEndpoint,
        fetch_network: bool,
    ) -> Result<MailboxPollReport, MailboxInboxError> {
        let mut receiver = self
            .receiver
            .try_lock()
            .map_err(|_| MailboxInboxError::Busy)?;
        let observed = receiver.opportunity(endpoint, fetch_network).await?;
        Ok(MailboxPollReport::observed(&observed))
    }
}
