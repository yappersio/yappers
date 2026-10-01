//! Scoped-room message-attachment network fetch (ADR 0055 plan slice
//! S7b1c): fetching a scoped channel message's attachment ciphertext from a
//! connected peer, beside `network/scoped.rs`'s own S7b1b methods (a
//! Space's approval join link and its avatar ciphertext) rather than
//! folding into that file. Same shape as every method there, minus its
//! first step: the caller starts the network (`ensure_running`) before this
//! call, so the call can be dropped at shutdown without cutting a start
//! short; see [`DesktopNetwork::fetch_scoped_attachment`]. As this file is a
//! child module of `network`, it reaches that private `full_supervisor` the
//! same way `network/scoped.rs` itself does.

use hub_app::{
    AccountNetworkSupervisorError, ScopedAttachmentFetchError, ScopedAttachmentFetchOutcome,
};
use hub_core::ids::{RoomChannelId, RoomId, RoomOperationId};

use super::DesktopNetwork;

impl DesktopNetwork {
    /// Fetches one scoped channel message's attachment ciphertext from a
    /// connected peer (ADR 0055 plan slice S23c2b/S7b1c). Needs a running
    /// network, which the caller starts first with [`Self::ensure_running`]:
    /// without one this is `Unconfigured`. It starts and recovers nothing
    /// itself, so a caller may drop this future half way -- the desktop does
    /// when shutdown begins -- without cutting a lifecycle step short. Takes
    /// `&mut self` like every network call of this type, though it changes
    /// nothing.
    pub async fn fetch_scoped_attachment(
        &mut self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        origin_operation_id: RoomOperationId,
        intent: &hub_app::AttachmentFetchIntent,
    ) -> Result<ScopedAttachmentFetchOutcome, DesktopScopedAttachmentFetchNetworkError> {
        self.full_supervisor()
            .ok_or(DesktopScopedAttachmentFetchNetworkError::Unconfigured)?
            .fetch_scoped_attachment(
                room_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
                intent,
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
