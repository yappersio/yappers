use hub_core::{
    ids::{AccountId, DeliveryId, PacketId},
    manifest::ManifestProofBytes,
    wire::ContentType,
};
use hub_crypto::{EntropyError, OsEntropy};
use hub_net::{IrohEndpointAddr, IrohEndpointId, endpoint_addr_from_hints};
use hub_store::{OutboxState, OutboxStoreError};

use crate::{
    DeliveryMailboxTarget, DeliveryRetryError, DeliveryRetryReport, DeliveryRetryTarget,
    FriendDeliveryPath, FriendPacketAuthoringError, HubApp, LocalDeviceNode, LocalHubCardError,
};

const ROUTE_FLUSH_LIMIT: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FriendPacketDelivery {
    pub peer_account: AccountId,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub path: FriendDeliveryPath,
}

pub async fn send_friend_packet(
    app: &HubApp,
    node: &LocalDeviceNode,
    peer_account: AccountId,
    content_type: ContentType,
    payload: &[u8],
    now_ms: u64,
) -> Result<FriendPacketDelivery, FriendPacketOutboundError> {
    let route = FriendPacketRoute::prepare(app, node, peer_account, now_ms)?;
    let mut entropy = OsEntropy;
    let authored = app.friend_packet_authoring().enqueue(
        node.shared_signing_device(),
        route.local_manifest_proof.clone(),
        peer_account,
        content_type,
        payload,
        now_ms,
        &mut entropy,
    )?;
    let delivery_id = authored.delivery.envelope.delivery_id;
    let packet_id = authored.delivery.envelope.packet_id;
    route.flush(app, node, now_ms, false).await?;
    let current = app
        .store()
        .outbox()
        .get(delivery_id)?
        .ok_or(FriendPacketOutboundError::DeliveryUnavailable)?;
    let path = match current.state {
        OutboxState::Delivered => FriendDeliveryPath::DirectReceipt,
        OutboxState::Pending if current.mailbox_copy.is_some() => FriendDeliveryPath::MailboxQueued,
        OutboxState::Pending => FriendDeliveryPath::Deferred,
        _ => return Err(FriendPacketOutboundError::UnexpectedDeliveryState),
    };
    Ok(FriendPacketDelivery {
        peer_account,
        delivery_id,
        packet_id,
        path,
    })
}

pub async fn retry_friend_deliveries(
    app: &HubApp,
    node: &LocalDeviceNode,
    peer_account: AccountId,
    now_ms: u64,
) -> Result<DeliveryRetryReport, FriendPacketOutboundError> {
    FriendPacketRoute::prepare(app, node, peer_account, now_ms)?
        .flush(app, node, now_ms, true)
        .await
        .map_err(Into::into)
}

struct FriendPacketRoute {
    local_account: AccountId,
    peer_account: AccountId,
    direct: IrohEndpointAddr,
    mailbox: DeliveryMailboxTarget,
    local_manifest_proof: ManifestProofBytes,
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
        let local_account = node.identity().account_id();
        let mailbox = DeliveryMailboxTarget::new(
            app,
            local_account,
            peer_account,
            mailbox_destination,
            node.shared_signing_device(),
            local_manifest_proof.clone(),
        )?;
        Ok(Self {
            local_account,
            peer_account,
            direct,
            mailbox,
            local_manifest_proof,
        })
    }

    async fn flush(
        &self,
        app: &HubApp,
        node: &LocalDeviceNode,
        now_ms: u64,
        force: bool,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        let target = DeliveryRetryTarget {
            destination: &self.direct,
            mailbox: Some(&self.mailbox),
            local_account: self.local_account,
            peer_account: self.peer_account,
            local_manifest_proof: &self.local_manifest_proof,
        };
        if force {
            app.delivery_retry()
                .flush_route_after_recovery(node.endpoint(), target, now_ms, ROUTE_FLUSH_LIMIT)
                .await
        } else {
            app.delivery_retry()
                .flush_route(node.endpoint(), target, now_ms, ROUTE_FLUSH_LIMIT)
                .await
        }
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
    #[error("authored delivery is unavailable")]
    DeliveryUnavailable,
    #[error("authored delivery entered an unexpected terminal state")]
    UnexpectedDeliveryState,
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
    Outbox(#[from] OutboxStoreError),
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
