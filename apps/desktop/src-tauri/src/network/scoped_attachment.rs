//! Attachment downloads through the running account network (ADR 0055 plan
//! slice S7b1c, test round 1 T29h, R-DESK-2): a scoped channel message's
//! attachment, a Space's avatar and a DM file all download through the
//! running runtime's attachment fetcher, which [`DesktopNetwork::attachment_fetcher`]
//! hands out under the `network` lock and the download then runs without. The
//! caller starts the network (`ensure_running`) first, under that same lock, so
//! a start is never cut short; the download itself can be dropped at shutdown.
//! As this file is a child module of `network`, it reaches that private
//! `full_supervisor` the same way `network/scoped.rs` itself does.

use hub_app::{
    AccountAttachmentFetcher, AccountNetworkSupervisorError, ScopedAttachmentFetchError,
};

use super::DesktopNetwork;

impl DesktopNetwork {
    /// The running runtime's attachment fetcher. Needs a running network,
    /// which the caller starts first with [`Self::ensure_running`]: without
    /// one this is `unconfigured`, the caller's own error for that case.
    pub fn attachment_fetcher<E: From<AccountNetworkSupervisorError>>(
        &self,
        unconfigured: E,
    ) -> Result<AccountAttachmentFetcher, E> {
        Ok(self
            .full_supervisor()
            .ok_or(unconfigured)?
            .attachment_fetcher()?)
    }
}

/// ADR 0055 plan slice S7b1c.
#[derive(Debug, thiserror::Error)]
pub enum DesktopScopedAttachmentFetchNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Fetch(#[from] ScopedAttachmentFetchError),
}
