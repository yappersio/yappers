use hub_core::{
    friend::{FriendDisplayName, FriendRequestBody},
    hub_card::HubCard,
    ids::{DeliveryId, FriendRequestId, IrohEndpointId, MailboxRequestId, PacketId},
    limits::DEFAULT_MAILBOX_COPY_TTL_MS,
    mailbox::{
        MailboxSubmitRequest, derive_friend_submission_capability_id, mailbox_packet_item_id,
    },
    wire::{MailboxItemKind, MailboxOutcome, WireVersion},
};
use hub_crypto::{EntropyError, OsEntropy};
use hub_net::{
    FriendControlBody, FriendRequestClient, MailboxClient, MailboxItemFrame,
    endpoint_addr_from_hints,
};
use hub_store::{OutboxMailboxCopyState, OutboxStoreError};

use crate::{AcceptFriendRequestError, HubApp, LocalDeviceNode, LocalHubCardError, RetryPolicy};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendRequestDeliveryPath {
    DirectReceipt,
    MailboxQueued,
    Deferred,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FriendRequestDelivery {
    pub peer_account: hub_core::ids::AccountId,
    pub request_id: FriendRequestId,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub path: FriendRequestDeliveryPath,
}

pub async fn send_friend_request(
    app: &HubApp,
    node: &LocalDeviceNode,
    peer_card: &HubCard,
    display_name: FriendDisplayName,
    now_ms: u64,
) -> Result<FriendRequestDelivery, FriendRequestOutboundError> {
    let local = app
        .prepared_local_hub_card(now_ms)?
        .ok_or(FriendRequestOutboundError::LocalHubCardUnavailable)?;
    let local_proof = local
        .card()
        .unsigned
        .inline_manifest_proof
        .clone()
        .ok_or(FriendRequestOutboundError::LocalManifestProofUnavailable)?;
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
    let envelope = &authored.delivery.envelope;
    let report = |path| FriendRequestDelivery {
        peer_account: peer_card.unsigned.account_id,
        request_id: authored.request_id,
        delivery_id: envelope.delivery_id,
        packet_id: envelope.packet_id,
        path,
    };

    let direct = endpoint_addr_from_hints(
        peer_card
            .unsigned
            .transport_binding
            .unsigned
            .iroh_endpoint_id,
        &peer_card
            .unsigned
            .transport_binding
            .unsigned
            .direct_addresses,
        &peer_card.unsigned.transport_binding.unsigned.relay_urls,
    )?;
    if let Ok(receipt) = FriendRequestClient::new()
        .send(
            node.endpoint(),
            direct,
            &FriendControlBody::Request(FriendRequestBody {
                version: WireVersion::new(),
                sender_manifest_governance_proof: local_proof.clone(),
                packet: envelope.clone(),
            }),
        )
        .await
        && app
            .deliveries()
            .apply_receipt_body(&receipt, now_ms)
            .is_ok()
    {
        return Ok(report(FriendRequestDeliveryPath::DirectReceipt));
    }

    let mailbox = endpoint_addr_from_hints(
        peer_card.unsigned.mailbox_service_endpoint_id,
        &peer_card.unsigned.mailbox_service_direct_addresses,
        &peer_card.unsigned.mailbox_service_relay_urls,
    )?;
    let requested_copy_expires_at_ms = now_ms
        .checked_add(DEFAULT_MAILBOX_COPY_TTL_MS)
        .ok_or(FriendRequestOutboundError::MailboxExpiryOverflow)?;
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
    Ok(report(if mailbox_accepted {
        FriendRequestDeliveryPath::MailboxQueued
    } else {
        FriendRequestDeliveryPath::Deferred
    }))
}

#[derive(Debug, thiserror::Error)]
pub enum FriendRequestOutboundError {
    #[error("local HubCard is unavailable; publish hub-key first")]
    LocalHubCardUnavailable,
    #[error("local HubCard has no inline manifest proof")]
    LocalManifestProofUnavailable,
    #[error("mailbox copy expiry overflow")]
    MailboxExpiryOverflow,
    #[error(transparent)]
    Authoring(#[from] AcceptFriendRequestError),
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    Outbox(#[from] OutboxStoreError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
}
