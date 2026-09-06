//! Generic packet delivery through the active account network.

use hub_core::ids::{AccountId, DeliveryId};

use crate::{
    AccountNetworkSupervisor, AccountNetworkSupervisorError, DeliveryCancelReport,
    DeliveryRetryReport, FriendPacketOutboundError,
    friend_packet_outbound::{
        cancel_friend_delivery_on_endpoint, retry_friend_delivery_on_endpoint,
    },
};

impl AccountNetworkSupervisor {
    pub async fn retry_delivery(
        &self,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<DeliveryRetryReport, AccountPacketError> {
        let app = self.shared_app();
        let mailbox = self.mailbox_route()?;
        let (identity, endpoint, device) = {
            let runtime = self.active_runtime()?;
            (
                runtime.identity(),
                runtime.endpoint().clone(),
                runtime.signing_device(),
            )
        };
        retry_friend_delivery_on_endpoint(
            &app,
            identity,
            &endpoint,
            device,
            &mailbox,
            peer_account,
            delivery_id,
            now_ms,
        )
        .await
        .map_err(Into::into)
    }

    pub async fn cancel_delivery(
        &self,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<DeliveryCancelReport, AccountPacketError> {
        let app = self.shared_app();
        let mailbox = self.mailbox_route()?;
        let (identity, endpoint, device) = {
            let runtime = self.active_runtime()?;
            (
                runtime.identity(),
                runtime.endpoint().clone(),
                runtime.signing_device(),
            )
        };
        cancel_friend_delivery_on_endpoint(
            &app,
            identity,
            &endpoint,
            device,
            &mailbox,
            peer_account,
            delivery_id,
            now_ms,
        )
        .await
        .map_err(Into::into)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountPacketError {
    #[error(transparent)]
    Network(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Outbound(#[from] FriendPacketOutboundError),
}
