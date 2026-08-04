//! Generic packet delivery through the active account network.

use hub_core::{
    ids::{AccountId, DeliveryId},
    wire::ContentType,
};

use crate::{
    AccountNetworkSupervisor, AccountNetworkSupervisorError, DeliveryCancelReport,
    DeliveryRetryReport, FriendPacketDelivery, FriendPacketOutboundError,
    friend_packet_outbound::{
        cancel_friend_delivery_on_endpoint, retry_friend_delivery_on_endpoint,
        send_friend_packet_on_endpoint,
    },
};

impl AccountNetworkSupervisor {
    pub async fn send_packet(
        &self,
        peer_account: AccountId,
        content_type: ContentType,
        payload: &[u8],
        now_ms: u64,
    ) -> Result<FriendPacketDelivery, AccountPacketError> {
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
        send_friend_packet_on_endpoint(
            &app,
            identity,
            &endpoint,
            device,
            &mailbox,
            peer_account,
            content_type,
            payload,
            now_ms,
        )
        .await
        .map_err(Into::into)
    }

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
