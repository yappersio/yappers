use hub_core::{
    friend::FriendDisplayName,
    hub_card::HubCard,
    ids::{DeliveryId, FriendRequestId, IrohEndpointId, MailboxRequestId, PacketId},
    limits::DEFAULT_MAILBOX_COPY_TTL_MS,
    mailbox::{
        MailboxSubmitRequest, derive_friend_submission_capability_id, mailbox_packet_item_id,
    },
    manifest::ManifestProofBytes,
    packet::PacketEnvelope,
    wire::{MailboxItemKind, MailboxOutcome, WireVersion},
};
use hub_crypto::{EntropyError, OsEntropy};
use hub_net::{
    FriendControlBody, FriendRequestClient, IrohEndpointAddr, MailboxClient, MailboxItemFrame,
    endpoint_addr_from_hints,
};
use hub_store::{AccountViewCheckpointStoreError, OutboxMailboxCopyState, OutboxStoreError};

use crate::{AcceptFriendRequestError, HubApp, LocalDeviceNode, LocalHubCardError, RetryPolicy};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendControlDeliveryPath {
    DirectReceipt,
    MailboxQueued,
    Deferred,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FriendControlDelivery {
    pub peer_account: hub_core::ids::AccountId,
    pub request_id: FriendRequestId,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub path: FriendControlDeliveryPath,
}

pub async fn send_friend_request(
    app: &HubApp,
    node: &LocalDeviceNode,
    peer_card: &HubCard,
    display_name: FriendDisplayName,
    now_ms: u64,
) -> Result<FriendControlDelivery, FriendControlOutboundError> {
    let routes = FriendControlRoutes::from_card(peer_card)?;
    let local = app
        .prepared_local_hub_card(now_ms)?
        .ok_or(FriendControlOutboundError::LocalHubCardUnavailable)?;
    let local_proof = local
        .card()
        .unsigned
        .inline_manifest_proof
        .clone()
        .ok_or(FriendControlOutboundError::LocalManifestProofUnavailable)?;
    let mut entropy = OsEntropy;
    let authored = app.friend_authoring().request(
        node.signing_device(),
        local_proof.clone(),
        local.card(),
        peer_card,
        display_name,
        None,
        now_ms,
        &mut entropy,
    )?;
    let envelope = authored.delivery.envelope;
    let path = deliver_friend_control(
        app,
        node,
        peer_card,
        local_proof,
        &envelope,
        &FriendControlBody::Request(authored.request),
        routes,
        now_ms,
    )
    .await?;
    Ok(FriendControlDelivery {
        peer_account: peer_card.unsigned.account_id,
        request_id: authored.request_id,
        delivery_id: envelope.delivery_id,
        packet_id: envelope.packet_id,
        path,
    })
}

pub async fn send_friend_accept(
    app: &HubApp,
    node: &LocalDeviceNode,
    request_id: FriendRequestId,
    now_ms: u64,
) -> Result<FriendControlDelivery, FriendControlOutboundError> {
    let local_account = node.identity().account_id();
    let peer_account = pending_peer_account(app, local_account, request_id)?;
    let peer_route = app
        .store()
        .hub_cards()
        .current(peer_account)?
        .ok_or(FriendControlOutboundError::PeerHubCardUnavailable)?;
    let peer_card = peer_route
        .cards()
        .first()
        .ok_or(FriendControlOutboundError::PeerHubCardUnavailable)?;
    let routes = FriendControlRoutes::from_card(peer_card)?;
    let local = app
        .prepared_local_hub_card(now_ms)?
        .ok_or(FriendControlOutboundError::LocalHubCardUnavailable)?;
    let local_proof = local
        .card()
        .unsigned
        .inline_manifest_proof
        .clone()
        .ok_or(FriendControlOutboundError::LocalManifestProofUnavailable)?;
    let mut entropy = OsEntropy;
    let authored = app.friend_authoring().accept(
        node.signing_device(),
        local_proof.clone(),
        local.card(),
        peer_account,
        request_id,
        now_ms,
        &mut entropy,
    )?;
    let envelope = authored.delivery.envelope;
    let path = deliver_friend_control(
        app,
        node,
        peer_card,
        local_proof,
        &envelope,
        &FriendControlBody::Decision(authored.decision),
        routes,
        now_ms,
    )
    .await?;
    Ok(FriendControlDelivery {
        peer_account,
        request_id,
        delivery_id: envelope.delivery_id,
        packet_id: envelope.packet_id,
        path,
    })
}

fn pending_peer_account(
    app: &HubApp,
    local_account: hub_core::ids::AccountId,
    request_id: FriendRequestId,
) -> Result<hub_core::ids::AccountId, FriendControlOutboundError> {
    let checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(local_account)?
        .ok_or(FriendControlOutboundError::PendingRequestUnavailable)?;
    let mut matches = checkpoint
        .snapshot
        .id_body
        .contacts
        .into_inner()
        .into_iter()
        .filter(|contact| {
            contact.state == hub_core::wire::ContactState::PENDING
                && contact.request_id == Some(request_id)
        });
    let peer_account = matches
        .next()
        .map(|contact| contact.peer_account)
        .ok_or(FriendControlOutboundError::PendingRequestUnavailable)?;
    if matches.next().is_some() {
        return Err(FriendControlOutboundError::AmbiguousPendingRequest);
    }
    Ok(peer_account)
}

struct FriendControlRoutes {
    direct: Option<IrohEndpointAddr>,
    mailbox: IrohEndpointAddr,
}

impl FriendControlRoutes {
    fn from_card(card: &HubCard) -> Result<Self, hub_net::EndpointHintError> {
        let direct = endpoint_addr_from_hints(
            card.unsigned.transport_binding.unsigned.iroh_endpoint_id,
            &card.unsigned.transport_binding.unsigned.direct_addresses,
            &card.unsigned.transport_binding.unsigned.relay_urls,
        )
        .ok();
        let mailbox = endpoint_addr_from_hints(
            card.unsigned.mailbox_service_endpoint_id,
            &card.unsigned.mailbox_service_direct_addresses,
            &card.unsigned.mailbox_service_relay_urls,
        )?;
        Ok(Self { direct, mailbox })
    }
}

#[allow(clippy::too_many_arguments)]
async fn deliver_friend_control(
    app: &HubApp,
    node: &LocalDeviceNode,
    peer_card: &HubCard,
    local_proof: ManifestProofBytes,
    envelope: &PacketEnvelope,
    body: &FriendControlBody,
    routes: FriendControlRoutes,
    now_ms: u64,
) -> Result<FriendControlDeliveryPath, FriendControlOutboundError> {
    if let Some(direct) = routes.direct
        && let Ok(receipt) = FriendRequestClient::new()
            .send(node.endpoint(), direct, body)
            .await
        && app
            .deliveries()
            .apply_receipt_body(&receipt, now_ms)
            .is_ok()
    {
        return Ok(FriendControlDeliveryPath::DirectReceipt);
    }

    let mailbox = routes.mailbox;
    let requested_copy_expires_at_ms = now_ms
        .checked_add(DEFAULT_MAILBOX_COPY_TTL_MS)
        .ok_or(FriendControlOutboundError::MailboxExpiryOverflow)?;
    let item_id = mailbox_packet_item_id(envelope.packet_id);
    let mut request_id = [0_u8; 16];
    request_id.copy_from_slice(&envelope.packet_id.as_bytes()[..16]);
    let request = MailboxSubmitRequest {
        version: WireVersion::new(),
        friend_submission_secret: peer_card.unsigned.friend_submission_secret,
        target_inbox_id: peer_card.unsigned.mailbox_inbox_id,
        item_kind: MailboxItemKind::PACKET,
        item_id,
        sender_manifest_proof: local_proof,
        requested_copy_expires_at_ms,
    };
    let mailbox_accepted = MailboxClient::new()
        .submit(
            node.endpoint(),
            mailbox.clone(),
            MailboxRequestId::from_bytes(request_id),
            &request,
            &MailboxItemFrame::Packet(envelope.clone()),
        )
        .await
        .is_ok_and(|response| response.outcome == MailboxOutcome::ACCEPTED);
    if mailbox_accepted {
        app.deliveries().record_mailbox_acknowledgement(
            envelope.delivery_id,
            OutboxMailboxCopyState {
                delivery_revision: envelope.delivery_revision,
                mailbox_endpoint_id: IrohEndpointId::from_bytes(*mailbox.id.as_bytes()),
                mailbox_inbox_id: peer_card.unsigned.mailbox_inbox_id,
                submission_capability_id: derive_friend_submission_capability_id(
                    peer_card.unsigned.friend_submission_secret,
                ),
                acknowledged_at_ms: now_ms,
                requested_copy_expires_at_ms,
            },
        )?;
    }
    app.deliveries().record_retry(
        envelope.delivery_id,
        now_ms,
        RetryPolicy::default().next_retry_at(now_ms, 0, envelope.delivery_id),
    )?;
    Ok(if mailbox_accepted {
        FriendControlDeliveryPath::MailboxQueued
    } else {
        FriendControlDeliveryPath::Deferred
    })
}

#[derive(Debug, thiserror::Error)]
pub enum FriendControlOutboundError {
    #[error("local HubCard is unavailable; publish hub-key first")]
    LocalHubCardUnavailable,
    #[error("local HubCard has no inline manifest proof")]
    LocalManifestProofUnavailable,
    #[error("pending friendship request is unavailable")]
    PendingRequestUnavailable,
    #[error("request id matches more than one pending friendship request")]
    AmbiguousPendingRequest,
    #[error("current peer HubCard is unavailable")]
    PeerHubCardUnavailable,
    #[error("mailbox copy expiry overflow")]
    MailboxExpiryOverflow,
    #[error(transparent)]
    Authoring(Box<AcceptFriendRequestError>),
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    Outbox(#[from] OutboxStoreError),
    #[error(transparent)]
    AccountView(#[from] AccountViewCheckpointStoreError),
    #[error(transparent)]
    HubCardStore(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
}

impl From<AcceptFriendRequestError> for FriendControlOutboundError {
    fn from(error: AcceptFriendRequestError) -> Self {
        Self::Authoring(Box::new(error))
    }
}
