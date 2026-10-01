//! DM file network fetch (test round 1, T29h): fetching one file of a DM
//! this device received from the sender's device that holds it, the DM twin
//! of `network/scoped_attachment.rs` and shaped exactly like it: the caller
//! starts the network (`ensure_running`) first, so the call can be dropped at
//! shutdown without cutting a start short.

use hub_app::{
    AccountNetworkSupervisorError, DirectMessageAttachmentFetchError,
    DirectMessageAttachmentFetchOutcome,
};
use hub_core::ids::{AccountId, ContentId, DeliveryId};

use super::DesktopNetwork;

impl DesktopNetwork {
    /// Fetches `content_id` of the DM archived under `delivery_id` in the
    /// conversation with `peer_account_id` from the sender's device. Needs a
    /// running network, which the caller starts first with
    /// [`Self::ensure_running`]: without one this is `Unconfigured`.
    pub async fn fetch_dm_attachment(
        &mut self,
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
        content_id: ContentId,
        intent: &hub_app::AttachmentFetchIntent,
    ) -> Result<DirectMessageAttachmentFetchOutcome, DesktopDmAttachmentFetchNetworkError> {
        self.full_supervisor()
            .ok_or(DesktopDmAttachmentFetchNetworkError::Unconfigured)?
            .fetch_direct_message_attachment(peer_account_id, delivery_id, content_id, intent)
            .await?
            .map_err(Into::into)
    }
}

/// Test round 1, T29h.
#[derive(Debug, thiserror::Error)]
pub enum DesktopDmAttachmentFetchNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Fetch(#[from] DirectMessageAttachmentFetchError),
}
