//! One ephemeral borrowed journal attempt; no wire or stored representation.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;

/// Existing restore-owner resources borrowed for one journal attempt.
pub(super) struct Attempt<'a> {
    /// Existing application and shared mailbox resources.
    pub(super) app: &'a Arc<crate::HubApp>,
    /// Already opened root/device journal credentials.
    pub(super) keys: &'a Arc<RestoreCredentials>,
    /// Pending journal progress; no phase implies remote freshness.
    pub(super) status: &'a mut hub_store::AccountRestoreJournalStatus,
    /// Existing privacy transport policy for this temporary restore endpoint.
    pub(super) mode: EndpointMode,
    /// Existing cancellation owner generation.
    pub(super) owner: u64,
    /// Existing owner cancellation fence.
    pub(super) cancel: &'a CancellationToken,
    /// Existing local progress notifications.
    pub(super) sender: &'a watch::Sender<AccountRestoreStatus>,
    /// Endpoint tracked by the existing runtime shutdown owner.
    pub(super) transport: &'a Arc<Mutex<Option<IrohEndpoint>>>,
    /// Rendezvous router tracked by the same shutdown owner.
    pub(super) router: &'a Arc<Mutex<Option<hub_net::HubRouter>>>,
    /// Whether this pass already waited through its locator window.
    pub(super) listened: &'a mut bool,
}
