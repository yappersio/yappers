use hub_core::{
    ids::{AccountId, DeliveryId, PacketId},
    manifest::ManifestProofBytes,
    wire::{ContentType, PayloadClass},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, IrohEndpointAddr, IrohEndpointId, endpoint_addr_from_hints};
use hub_store::{LocalIdentity, OutboxState};

use crate::{
    DefaultMailboxRoute, DeliveryCancelReport, DeliveryMailboxTarget, DeliveryRetryError,
    DeliveryRetryReport, DeliveryRetryTarget, FriendDeliveryPath, FriendPacketAuthoringError,
    HubApp, LocalDeviceNode, LocalHubCardError,
    delivery_retry::{DeliveryManifestRefreshContext, DeliveryRetryBatch},
};

const ROUTE_FLUSH_LIMIT: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FriendPacketDelivery {
    pub peer_account: AccountId,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub path: FriendDeliveryPath,
    pub delivery_state_degraded: bool,
}

pub async fn send_friend_packet(
    app: &HubApp,
    node: &LocalDeviceNode,
    peer_account: AccountId,
    content_type: ContentType,
    payload: &[u8],
    now_ms: u64,
) -> Result<FriendPacketDelivery, FriendPacketOutboundError> {
    send_friend_packet_with_payload_class(
        app,
        node,
        peer_account,
        content_type,
        PayloadClass::INLINE,
        payload,
        now_ms,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn send_friend_content_reference(
    app: &HubApp,
    node: &LocalDeviceNode,
    peer_account: AccountId,
    content_type: ContentType,
    payload: &[u8],
    now_ms: u64,
) -> Result<FriendPacketDelivery, FriendPacketOutboundError> {
    send_friend_packet_with_payload_class(
        app,
        node,
        peer_account,
        content_type,
        PayloadClass::CONTENT_REF,
        payload,
        now_ms,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn send_friend_packet_with_payload_class(
    app: &HubApp,
    node: &LocalDeviceNode,
    peer_account: AccountId,
    content_type: ContentType,
    payload_class: PayloadClass,
    payload: &[u8],
    now_ms: u64,
) -> Result<FriendPacketDelivery, FriendPacketOutboundError> {
    let route = FriendPacketRoute::prepare(app, node, peer_account, now_ms)?;
    send_friend_packet_with_route(
        app,
        node.endpoint(),
        node.shared_signing_device(),
        route,
        FriendPacketPayload {
            content_type,
            payload_class,
            bytes: payload,
        },
        now_ms,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn send_friend_packet_on_endpoint(
    app: &std::sync::Arc<HubApp>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    device: std::sync::Arc<DeviceKeyBundle>,
    mailbox: &DefaultMailboxRoute,
    peer_account: AccountId,
    content_type: ContentType,
    payload: &[u8],
    now_ms: u64,
) -> Result<FriendPacketDelivery, FriendPacketOutboundError> {
    let mut entropy = OsEntropy;
    let route = FriendPacketRoute::prepare_for_active_device(
        app,
        identity,
        endpoint,
        &device,
        mailbox,
        peer_account,
        now_ms,
        &mut entropy,
    )?;
    send_friend_packet_with_route(
        app,
        endpoint,
        device,
        route,
        FriendPacketPayload {
            content_type,
            payload_class: PayloadClass::INLINE,
            bytes: payload,
        },
        now_ms,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn retry_friend_delivery_on_endpoint(
    app: &std::sync::Arc<HubApp>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    device: std::sync::Arc<DeviceKeyBundle>,
    mailbox: &DefaultMailboxRoute,
    peer_account: AccountId,
    delivery_id: DeliveryId,
    now_ms: u64,
) -> Result<DeliveryRetryReport, FriendPacketOutboundError> {
    let mut entropy = OsEntropy;
    FriendPacketRoute::prepare_for_active_device(
        app,
        identity,
        endpoint,
        &device,
        mailbox,
        peer_account,
        now_ms,
        &mut entropy,
    )?
    .flush_delivery(app, endpoint, delivery_id, now_ms)
    .await
    .map_err(Into::into)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn cancel_friend_delivery_on_endpoint(
    app: &std::sync::Arc<HubApp>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    device: std::sync::Arc<DeviceKeyBundle>,
    mailbox: &DefaultMailboxRoute,
    peer_account: AccountId,
    delivery_id: DeliveryId,
    now_ms: u64,
) -> Result<DeliveryCancelReport, FriendPacketOutboundError> {
    let local_account = identity.account_id();
    let (mut report, mailbox_copy) = app
        .delivery_retry()
        .cancel_local_capture(local_account, peer_account, delivery_id, now_ms)
        .await?;
    let Some((envelope, copy)) = mailbox_copy else {
        return Ok(report);
    };
    let mut entropy = OsEntropy;
    let Ok(route) = FriendPacketRoute::prepare_for_active_device(
        app,
        identity,
        endpoint,
        &device,
        mailbox,
        peer_account,
        now_ms,
        &mut entropy,
    ) else {
        return Ok(report);
    };
    if app
        .delivery_retry()
        .delete_cancelled_mailbox_copy(
            endpoint,
            &route.mailbox.delete_target(),
            &envelope,
            copy,
            now_ms,
        )
        .await
    {
        report.mailbox_delete = crate::MailboxDeleteResult::Deleted;
    }
    Ok(report)
}

async fn send_friend_packet_with_route(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    device: std::sync::Arc<DeviceKeyBundle>,
    route: FriendPacketRoute,
    payload: FriendPacketPayload<'_>,
    now_ms: u64,
) -> Result<FriendPacketDelivery, FriendPacketOutboundError> {
    let mut entropy = OsEntropy;
    let authored = app.friend_packet_authoring().enqueue_with_payload_class(
        device,
        route.local_manifest_proof.clone(),
        route.peer_account,
        payload.content_type,
        payload.payload_class,
        payload.bytes,
        now_ms,
        &mut entropy,
    )?;
    let delivery_id = authored.delivery.envelope.delivery_id;
    let packet_id = authored.delivery.envelope.packet_id;
    let flush_failed = route.flush(app, endpoint, now_ms, false).await.is_err();
    let (path, state_degraded) = delivery_path(app, delivery_id);
    Ok(FriendPacketDelivery {
        peer_account: route.peer_account,
        delivery_id,
        packet_id,
        path,
        delivery_state_degraded: flush_failed || state_degraded,
    })
}

struct FriendPacketPayload<'payload> {
    content_type: ContentType,
    payload_class: PayloadClass,
    bytes: &'payload [u8],
}

pub async fn retry_friend_deliveries(
    app: &HubApp,
    node: &LocalDeviceNode,
    peer_account: AccountId,
    now_ms: u64,
) -> Result<DeliveryRetryReport, FriendPacketOutboundError> {
    FriendPacketRoute::prepare(app, node, peer_account, now_ms)?
        .flush(app, node.endpoint(), now_ms, true)
        .await
        .map_err(Into::into)
}

fn delivery_path(app: &HubApp, delivery_id: DeliveryId) -> (FriendDeliveryPath, bool) {
    match app.store().outbox().status(delivery_id) {
        Ok(Some(status)) if status.state == OutboxState::Delivered => {
            (FriendDeliveryPath::DirectReceipt, false)
        }
        Ok(Some(status)) if status.state == OutboxState::Pending => {
            match app.store().outbox().get(delivery_id) {
                Ok(Some(current)) if current.mailbox_copy.is_some() => {
                    (FriendDeliveryPath::MailboxSubmitted, false)
                }
                Ok(Some(_)) => (FriendDeliveryPath::Deferred, false),
                Ok(None) | Err(_) => (FriendDeliveryPath::Deferred, true),
            }
        }
        Ok(Some(_)) | Ok(None) | Err(_) => (FriendDeliveryPath::Deferred, true),
    }
}

struct FriendPacketRoute {
    device: std::sync::Arc<DeviceKeyBundle>,
    local_account: AccountId,
    peer_account: AccountId,
    direct: IrohEndpointAddr,
    mailbox: DeliveryMailboxTarget,
    local_manifest_proof: ManifestProofBytes,
    manifest_refresh: Option<DeliveryManifestRefreshContext>,
}

impl FriendPacketRoute {
    fn prepare(
        app: &HubApp,
        node: &LocalDeviceNode,
        peer_account: AccountId,
        now_ms: u64,
    ) -> Result<Self, FriendPacketOutboundError> {
        let local = app
            .prepared_local_hub_card(now_ms)?
            .ok_or(FriendPacketOutboundError::LocalHubCardUnavailable)?;
        let local_manifest_proof = local
            .card()
            .unsigned
            .inline_manifest_proof
            .clone()
            .ok_or(FriendPacketOutboundError::LocalManifestProofUnavailable)?;
        Self::from_local_proof(
            app,
            node.identity().account_id(),
            peer_account,
            local_manifest_proof,
            node.shared_signing_device(),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_for_active_device(
        app: &std::sync::Arc<HubApp>,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &std::sync::Arc<DeviceKeyBundle>,
        mailbox: &DefaultMailboxRoute,
        peer_account: AccountId,
        now_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, FriendPacketOutboundError> {
        let local = app.prepare_local_hub_card_for_active_device(
            identity, endpoint, device, mailbox, now_ms, entropy,
        )?;
        let local_manifest_proof = local
            .card()
            .unsigned
            .inline_manifest_proof
            .clone()
            .ok_or(FriendPacketOutboundError::LocalManifestProofUnavailable)?;
        Self::from_local_proof(
            app,
            identity.account_id(),
            peer_account,
            local_manifest_proof,
            std::sync::Arc::clone(device),
            Some(std::sync::Arc::clone(app)),
        )
    }

    fn from_local_proof(
        app: &HubApp,
        local_account: AccountId,
        peer_account: AccountId,
        local_manifest_proof: ManifestProofBytes,
        device: std::sync::Arc<DeviceKeyBundle>,
        refresh_app: Option<std::sync::Arc<HubApp>>,
    ) -> Result<Self, FriendPacketOutboundError> {
        let peer = app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(FriendPacketOutboundError::PeerHubCardUnavailable)?;
        let card = peer
            .cards()
            .first()
            .ok_or(FriendPacketOutboundError::PeerHubCardUnavailable)?;
        let mailbox_destination = endpoint_addr_from_hints(
            card.unsigned.mailbox_service_endpoint_id,
            &card.unsigned.mailbox_service_direct_addresses,
            &card.unsigned.mailbox_service_relay_urls,
        )?;
        let direct = endpoint_addr_from_hints(
            card.unsigned.transport_binding.unsigned.iroh_endpoint_id,
            &card.unsigned.transport_binding.unsigned.direct_addresses,
            &card.unsigned.transport_binding.unsigned.relay_urls,
        )
        .or_else(|_| {
            IrohEndpointId::from_bytes(
                card.unsigned
                    .transport_binding
                    .unsigned
                    .iroh_endpoint_id
                    .as_bytes(),
            )
            .map(IrohEndpointAddr::new)
            .map_err(|_| hub_net::EndpointHintError::InvalidEndpointId)
        })?;
        let mailbox = DeliveryMailboxTarget::new(
            app,
            local_account,
            peer_account,
            mailbox_destination,
            std::sync::Arc::clone(&device),
            local_manifest_proof.clone(),
        )?;
        let retry_target = DeliveryRetryTarget {
            destination: &direct,
            mailbox: Some(&mailbox),
            local_device: &device,
            local_account,
            peer_account,
            local_manifest_proof: &local_manifest_proof,
        };
        let manifest_refresh = refresh_app
            .map(|refresh_app| {
                DeliveryManifestRefreshContext::new(
                    refresh_app,
                    retry_target,
                    std::sync::Arc::clone(&device),
                    card.unsigned.transport_binding.unsigned.device_id,
                    card.unsigned.transport_binding.unsigned.device_generation,
                )
            })
            .transpose()?;
        Ok(Self {
            device,
            local_account,
            peer_account,
            direct,
            mailbox,
            local_manifest_proof,
            manifest_refresh,
        })
    }

    async fn flush(
        &self,
        app: &HubApp,
        endpoint: &IrohEndpoint,
        now_ms: u64,
        force: bool,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        let target = DeliveryRetryTarget {
            destination: &self.direct,
            mailbox: Some(&self.mailbox),
            local_device: &self.device,
            local_account: self.local_account,
            peer_account: self.peer_account,
            local_manifest_proof: &self.local_manifest_proof,
        };
        app.delivery_retry()
            .flush_route_configured(
                endpoint,
                target,
                self.manifest_refresh.as_ref(),
                DeliveryRetryBatch::route(now_ms, ROUTE_FLUSH_LIMIT, force),
            )
            .await
    }

    async fn flush_delivery(
        &self,
        app: &HubApp,
        endpoint: &IrohEndpoint,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        let target = DeliveryRetryTarget {
            destination: &self.direct,
            mailbox: Some(&self.mailbox),
            local_device: &self.device,
            local_account: self.local_account,
            peer_account: self.peer_account,
            local_manifest_proof: &self.local_manifest_proof,
        };
        app.delivery_retry()
            .flush_route_configured(
                endpoint,
                target,
                self.manifest_refresh.as_ref(),
                DeliveryRetryBatch::delivery(now_ms, delivery_id),
            )
            .await
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketOutboundError {
    #[error("local HubCard is unavailable; publish hub-key first")]
    LocalHubCardUnavailable,
    #[error("local HubCard has no inline manifest proof")]
    LocalManifestProofUnavailable,
    #[error("current peer HubCard is unavailable")]
    PeerHubCardUnavailable,
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
    #[error(transparent)]
    HubCardStore(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    Authoring(Box<FriendPacketAuthoringError>),
    #[error(transparent)]
    Retry(Box<DeliveryRetryError>),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
}

impl From<FriendPacketAuthoringError> for FriendPacketOutboundError {
    fn from(error: FriendPacketAuthoringError) -> Self {
        Self::Authoring(Box::new(error))
    }
}

impl From<DeliveryRetryError> for FriendPacketOutboundError {
    fn from(error: DeliveryRetryError) -> Self {
        Self::Retry(Box::new(error))
    }
}
