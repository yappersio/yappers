use hub_core::{
    ids::{AccountId, DeliveryId, PacketId},
    wire::{ContentType, PayloadClass},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, OsEntropy};
use hub_net::{IrohEndpoint, IrohEndpointAddr};
use hub_store::{LocalIdentity, OutboxState};

use crate::{
    DeliveryCancelReport, DeliveryMailboxTarget, DeliveryRetryError, DeliveryRetryReport,
    DeliveryRetryTarget, FriendDeliveryPath, FriendPacketAuthoringError, HubApp, LocalDeviceNode,
    LocalHubCardError,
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

pub fn enqueue_friend_packet_for_retry(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account: AccountId,
    content_type: ContentType,
    payload: &[u8],
    now_ms: u64,
) -> Result<FriendPacketDelivery, FriendPacketOutboundError> {
    let mut entropy = OsEntropy;
    let local_authority = app.current_manifest_authority(local_account)?;
    let delivery = app.friend_packet_authoring().enqueue_with_payload_class(
        device,
        local_authority,
        peer_account,
        content_type,
        PayloadClass::INLINE,
        payload,
        now_ms,
        &mut entropy,
    )?;
    app.signal_delivery_retry_for_new_work(local_account, peer_account);
    Ok(FriendPacketDelivery {
        peer_account,
        delivery_id: delivery.envelope.delivery_id,
        packet_id: delivery.envelope.packet_id,
        path: FriendDeliveryPath::Deferred,
        delivery_state_degraded: false,
    })
}

/// [`enqueue_friend_packet_for_retry`] for a poll's fallback message: the
/// enqueue keeps the definition `owed` the message owes in the same write,
/// until a definition of the message is held.
#[allow(clippy::too_many_arguments)]
pub fn enqueue_friend_packet_owing_poll(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account: AccountId,
    content_type: ContentType,
    payload: &[u8],
    now_ms: u64,
    owed: &hub_core::direct_message::DirectMessagePoll,
) -> Result<FriendPacketDelivery, FriendPacketOutboundError> {
    let mut entropy = OsEntropy;
    let local_authority = app.current_manifest_authority(local_account)?;
    let delivery = app.friend_packet_authoring().enqueue_owing_poll(
        device,
        local_authority,
        peer_account,
        content_type,
        payload,
        now_ms,
        owed,
        &mut entropy,
    )?;
    app.signal_delivery_retry_for_new_work(local_account, peer_account);
    Ok(FriendPacketDelivery {
        peer_account,
        delivery_id: delivery.envelope.delivery_id,
        packet_id: delivery.envelope.packet_id,
        path: FriendDeliveryPath::Deferred,
        delivery_state_degraded: false,
    })
}

/// Queues the friend packet a stored mini app update owes and settles it in the same write.
/// False when it was queued already; nothing is written then.
pub fn enqueue_owed_app_update(
    app: &HubApp,
    device: &DeviceKeyBundle,
    owed: &hub_store::WebxdcOwedPacket,
) -> Result<bool, FriendPacketOutboundError> {
    let mut entropy = OsEntropy;
    let local_authority = app.current_manifest_authority(owed.account)?;
    match app.friend_packet_authoring().enqueue_owed_app_update(
        device,
        local_authority,
        owed,
        &mut entropy,
    ) {
        Ok(_) => {
            app.signal_delivery_retry_for_new_work(owed.account, owed.peer);
            Ok(true)
        }
        Err(FriendPacketAuthoringError::Outbox(hub_store::OutboxStoreError::AppUpdateSettled)) => {
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

/// [`enqueue_friend_packet_for_retry`] for the DM the send request
/// `request_id` of this device's user names (FE-02): the enqueue drops the
/// request's unsent row and keeps the delivery as its receipt in one write. A
/// request that committed already answers with that delivery and enqueues
/// nothing, so a retry never sends a second DM; a receipt for a message
/// elsewhere is [`FriendPacketOutboundError::SendRequestMismatch`].
#[allow(clippy::too_many_arguments)]
pub fn enqueue_friend_packet_completing_send(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account: AccountId,
    content_type: ContentType,
    payload: &[u8],
    now_ms: u64,
    request_id: hub_store::SendRequestId,
) -> Result<FriendPacketDelivery, FriendPacketOutboundError> {
    let request = hub_store::PendingSendRequest {
        owner: hub_store::PendingSendOwner {
            account_id: local_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        },
        request_id,
    };
    if let Some(receipt) = app.store().send_receipt(request.owner, request_id)? {
        return delivered_by_receipt(receipt, peer_account);
    }
    let mut entropy = OsEntropy;
    let local_authority = app.current_manifest_authority(local_account)?;
    let delivery = match app.friend_packet_authoring().enqueue_completing_send(
        device,
        local_authority,
        peer_account,
        content_type,
        PayloadClass::INLINE,
        payload,
        now_ms,
        Some(request),
        &mut entropy,
    ) {
        Err(FriendPacketAuthoringError::Outbox(hub_store::OutboxStoreError::PendingSend(
            hub_store::PendingSendError::AlreadySent(receipt),
        ))) => return delivered_by_receipt(*receipt, peer_account),
        result => result?,
    };
    app.signal_delivery_retry_for_new_work(local_account, peer_account);
    Ok(FriendPacketDelivery {
        peer_account,
        delivery_id: delivery.envelope.delivery_id,
        packet_id: delivery.envelope.packet_id,
        path: FriendDeliveryPath::Deferred,
        delivery_state_degraded: false,
    })
}

/// The DM a committed send request names, when it went to `peer_account`.
fn delivered_by_receipt(
    receipt: hub_store::SendReceipt,
    peer_account: AccountId,
) -> Result<FriendPacketDelivery, FriendPacketOutboundError> {
    match receipt {
        hub_store::SendReceipt::Direct {
            peer_account_id,
            delivery_id,
            packet_id,
        } if peer_account_id == peer_account => Ok(FriendPacketDelivery {
            peer_account,
            delivery_id,
            packet_id,
            path: FriendDeliveryPath::Deferred,
            delivery_state_degraded: false,
        }),
        _ => Err(FriendPacketOutboundError::SendRequestMismatch),
    }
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

/// Stops this local delivery; uncertain store copies keep their original Status work.
pub(crate) async fn cancel_friend_delivery_locally(
    app: &std::sync::Arc<HubApp>,
    identity: LocalIdentity,
    peer_account: AccountId,
    delivery_id: DeliveryId,
    now_ms: u64,
) -> Result<DeliveryCancelReport, FriendPacketOutboundError> {
    let local_account = identity.account_id();
    app.delivery_retry()
        .cancel_local(local_account, peer_account, delivery_id, now_ms)
        .await
        .map_err(Into::into)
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
    let local_authority = app.current_manifest_authority(route.local_account)?;
    let delivery = app.friend_packet_authoring().enqueue_with_payload_class(
        device.as_ref(),
        local_authority,
        route.peer_account,
        payload.content_type,
        payload.payload_class,
        payload.bytes,
        now_ms,
        &mut entropy,
    )?;
    let delivery_id = delivery.envelope.delivery_id;
    let packet_id = delivery.envelope.packet_id;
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
                Ok(Some(current)) => {
                    let key = hub_store::mailbox::send_intent::SendKey {
                        account: current.envelope.from_account,
                        logical_id: delivery_id,
                        revision: current.envelope.delivery_revision,
                        kind: hub_core::mailbox::copy::InnerKind::PACKET,
                    };
                    match app.store().mailbox().send_observation(key) {
                        Ok(Some(observation)) if observation.ever_committed => {
                            (FriendDeliveryPath::MailboxSubmitted, false)
                        }
                        Ok(_) => (FriendDeliveryPath::Deferred, false),
                        Err(_) => (FriendDeliveryPath::Deferred, true),
                    }
                }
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
    manifest_refresh: Option<DeliveryManifestRefreshContext>,
}

impl FriendPacketRoute {
    fn prepare(
        app: &HubApp,
        node: &LocalDeviceNode,
        peer_account: AccountId,
        now_ms: u64,
    ) -> Result<Self, FriendPacketOutboundError> {
        app.prepared_local_hub_card(now_ms)?
            .ok_or(FriendPacketOutboundError::LocalHubCardUnavailable)?;
        Self::from_current_authority(
            app,
            node.identity().account_id(),
            peer_account,
            node.shared_signing_device(),
            None,
        )
    }

    fn from_current_authority(
        app: &HubApp,
        local_account: AccountId,
        peer_account: AccountId,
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
        let direct = hub_net::endpoint_addr_from_device_route(
            card.unsigned.iroh_endpoint_id,
            card.unsigned.route.as_ref(),
        )?;
        let mailbox = DeliveryMailboxTarget::new(
            app,
            local_account,
            peer_account,
            std::sync::Arc::clone(&device),
        )?;
        let retry_target = DeliveryRetryTarget {
            destination: &direct,
            mailbox: Some(&mailbox),
            local_device: &device,
            local_account,
            peer_account,
        };
        let manifest_refresh = refresh_app
            .map(|refresh_app| {
                DeliveryManifestRefreshContext::new(
                    refresh_app,
                    retry_target,
                    std::sync::Arc::clone(&device),
                    card.unsigned.signer_device_id,
                    card.unsigned.signer_device_generation,
                )
            })
            .transpose()?;
        Ok(Self {
            device,
            local_account,
            peer_account,
            direct,
            mailbox,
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
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketOutboundError {
    #[error("local HubCard is unavailable; publish hub-key first")]
    LocalHubCardUnavailable,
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
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    /// FE-02: this device's unsent-message rows could not be read.
    #[error(transparent)]
    PendingSend(#[from] hub_store::PendingSendError),
    /// FE-02: the send request committed already, as a message other than
    /// the one this send names.
    #[error("the send request committed already as another message")]
    SendRequestMismatch,
}

impl FriendPacketOutboundError {
    /// MEDIUM-1: whether the send failed only because the account's current
    /// view was unavailable -- at its contact check or in its final write --
    /// which committed nothing. Under `with_stored_account_view` its caller
    /// makes the view current with its lock released and sends again.
    #[must_use]
    pub fn is_account_view_unavailable(&self) -> bool {
        matches!(
            self,
            Self::Authoring(error) if matches!(
                error.as_ref(),
                FriendPacketAuthoringError::AccountViewUnavailable
                    | FriendPacketAuthoringError::Outbox(
                        hub_store::OutboxStoreError::AccountViewUnavailable
                    )
            )
        )
    }

    /// Whether the peer is no friend now: no packet goes to them until they are one again.
    #[must_use]
    pub fn is_contact_not_accepted(&self) -> bool {
        matches!(
            self,
            Self::Authoring(error) if matches!(
                error.as_ref(),
                FriendPacketAuthoringError::ContactNotAccepted
                    | FriendPacketAuthoringError::Outbox(
                        hub_store::OutboxStoreError::ContactNotAccepted
                    )
            )
        )
    }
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
