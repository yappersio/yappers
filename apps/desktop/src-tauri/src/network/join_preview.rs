//! The Space join preview through the running account network (test round
//! 1, T8; see `hub_app`'s `account_join_preview`). Like `short_codes.rs`, it
//! starts the network first when it is not running; unlike it, it hands back
//! a previewer rather than a result, so the preview waits on a peer without
//! holding this network.

use std::sync::Arc;

use hub_app::{AccountNetworkSupervisorError, HubApp, ScopedJoinPreviewer};

use super::DesktopNetwork;

impl DesktopNetwork {
    /// A previewer for `input` -- an invite link, a join link or a Space
    /// code -- over the running network.
    pub async fn scoped_join_previewer(
        &mut self,
        app: Arc<HubApp>,
        input: &str,
    ) -> Result<ScopedJoinPreviewer, DesktopJoinPreviewNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopJoinPreviewNetworkError::Unconfigured);
        }
        Ok(self
            .full_supervisor_mut()
            .ok_or(DesktopJoinPreviewNetworkError::Unconfigured)?
            .scoped_join_previewer(input)?)
    }
}

/// Test round 1, T8.
#[derive(Debug, thiserror::Error)]
pub enum DesktopJoinPreviewNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
}
