//! Short codes through the running account network (plan slice FF1): the
//! personal friend code, Space codes, resolving a typed code, and the
//! friend invite a Space member's card leads to. Each method starts the
//! network first when it is not running and hands back the supervisor's
//! short-code client (`hub_app`'s `account_short_codes`), as `join_preview.rs`
//! hands back a previewer: the registry's network round trips then run without
//! this network (R-DESK-2).

use std::sync::Arc;

use hub_app::{
    AccountNetworkSupervisorError, AccountShortCodeClient, AccountShortCodeError, HubApp,
};
use hub_core::friend_invite::FriendInvite;

use super::DesktopNetwork;

impl DesktopNetwork {
    /// The running network's short-code client.
    pub async fn short_code_client(
        &mut self,
        app: Arc<HubApp>,
    ) -> Result<AccountShortCodeClient, DesktopShortCodeNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopShortCodeNetworkError::Unconfigured);
        }
        Ok(self
            .full_supervisor_mut()
            .ok_or(DesktopShortCodeNetworkError::Unconfigured)?
            .short_code_client()?)
    }

    /// The running account endpoint, for a direct account protocol call.
    pub async fn account_endpoint(
        &mut self,
        app: Arc<HubApp>,
    ) -> Result<hub_net::IrohEndpoint, DesktopShortCodeNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopShortCodeNetworkError::Unconfigured);
        }
        self.full_supervisor_mut()
            .and_then(|supervisor| supervisor.mailbox_endpoint())
            .ok_or(DesktopShortCodeNetworkError::Unconfigured)
    }

    /// A fresh friend invite, which the personal friend code publishes, and
    /// the client to publish it with.
    pub async fn friend_code_publication(
        &mut self,
        app: Arc<HubApp>,
        now_ms: u64,
    ) -> Result<(FriendInvite, AccountShortCodeClient), DesktopShortCodeNetworkError> {
        let client = self.short_code_client(app).await?;
        let invite = self
            .full_supervisor_mut()
            .ok_or(DesktopShortCodeNetworkError::Unconfigured)?
            .prepare_code_invite(now_ms)
            .await?;
        Ok((invite, client))
    }
}

/// Plan slice FF1.
#[derive(Debug, thiserror::Error)]
pub enum DesktopShortCodeNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    ShortCode(#[from] AccountShortCodeError),
}
