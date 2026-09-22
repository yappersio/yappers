//! Scoped-room message-attachment network fetch (ADR 0055 plan slice
//! S7b1c): fetching a scoped channel message's attachment ciphertext from a
//! connected peer, beside `network/scoped.rs`'s own S7b1b methods (a
//! Space's approval join link and its avatar ciphertext) rather than
//! folding into that file. Same shape as every method there: `if
//! !self.ensure_running(app).await? { Unconfigured }` then
//! `self.full_supervisor().ok_or(Unconfigured)?.<call>(…)`; see
//! `redeem_scoped_invite`'s own doc in the parent module for why. As this
//! file is a child module of `network`, it reaches that private
//! `full_supervisor` the same way `network/scoped.rs` itself does.

use std::sync::Arc;

use hub_app::{
    AccountNetworkSupervisorError, HubApp, ScopedAttachmentFetchError, ScopedAttachmentFetchOutcome,
};
use hub_core::ids::{RoomChannelId, RoomId, RoomOperationId};

use super::DesktopNetwork;

impl DesktopNetwork {
    /// Fetches one scoped channel message's attachment ciphertext from a
    /// connected peer (ADR 0055 plan slice S23c2b/S7b1c).
    pub async fn fetch_scoped_attachment(
        &mut self,
        app: Arc<HubApp>,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        origin_operation_id: RoomOperationId,
    ) -> Result<ScopedAttachmentFetchOutcome, DesktopScopedAttachmentFetchNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopScopedAttachmentFetchNetworkError::Unconfigured);
        }
        self.full_supervisor()
            .ok_or(DesktopScopedAttachmentFetchNetworkError::Unconfigured)?
            .fetch_scoped_attachment(
                room_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
            )
            .await?
            .map_err(Into::into)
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
