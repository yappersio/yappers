use std::time::Duration;

use hub_core::{
    friend::FriendDisplayName,
    hub_card::HubCard,
    ids::{AccountId, DeliveryId, FriendRequestId, IrohEndpointId, MailboxRequestId, PacketId},
    limits::DEFAULT_MAILBOX_COPY_TTL_MS,
    mailbox::{
        MailboxItemAuthority, MailboxSubmitRequest, MailboxSubmitRequestExt,
        derive_friend_submission_capability_id, mailbox_packet_item_id,
    },
    packet::PacketEnvelope,
    request_work::RequestWork,
    sender_authority::{ArtifactAuthorityPagePlan, ArtifactKind},
    wire::{MailboxItemKind, MailboxOutcome, WireVersion},
};
use hub_crypto::{EntropyError, OsEntropy, WorkError, friend_request_work_challenge};
use hub_net::{
    FriendControlBody, FriendRequestClient, IrohEndpoint, IrohEndpointAddr, MailboxClient,
    MailboxItemFrame, endpoint_addr_from_hints,
};
use hub_store::{AccountViewCheckpointStoreError, LocalIdentity, OutboxMailboxCopyState};

use crate::friend_code_resolution::retry_mailbox_transport;
use crate::{
    AcceptFriendRequestError, ApplyReceiptError, HubApp, LocalDeviceNode, LocalHubCardError,
    RetryPolicy,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendDeliveryPath {
    DirectReceipt,
    MailboxSubmitted,
    Deferred,
    /// The recipient's pending-request window is full: it kept nothing, and the request is
    /// sent again later (R-FRIEND-6).
    RetryLater,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FriendControlDelivery {
    pub peer_account: hub_core::ids::AccountId,
    pub request_id: FriendRequestId,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub path: FriendDeliveryPath,
    pub delivery_state_degraded: bool,
}

/// Sends a friend request to `peer_card`'s account, carrying `work` when its friend code's
/// ticket asked work of strangers ([`solve_friend_request_work`], backlog item 7h).
pub async fn send_friend_request(
    app: &HubApp,
    node: &LocalDeviceNode,
    peer_card: &HubCard,
    display_name: FriendDisplayName,
    work: Option<RequestWork>,
    now_ms: u64,
) -> Result<FriendControlDelivery, FriendControlOutboundError> {
    send_friend_request_on_endpoint(
        app,
        node.endpoint(),
        node.signing_device(),
        peer_card,
        display_name,
        work,
        now_ms,
    )
    .await
}

pub(crate) async fn send_friend_request_on_endpoint(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    device: &hub_crypto::DeviceKeyBundle,
    peer_card: &HubCard,
    display_name: FriendDisplayName,
    work: Option<RequestWork>,
    now_ms: u64,
) -> Result<FriendControlDelivery, FriendControlOutboundError> {
    let routes = FriendControlRoutes::from_card(peer_card)?;
    let requested_copy_expires_at_ms = mailbox_copy_expiry(now_ms)?;
    let local = app
        .prepared_local_hub_card(now_ms)?
        .ok_or(FriendControlOutboundError::LocalHubCardUnavailable)?;
    let local_account = local.card().unsigned.account_id;
    let local_authority = app.current_manifest_authority(local_account)?;
    // Owner 2026-10-13: a thumbnail of the sender's photo, made once per photo.
    let preview = app.friend_request_preview(local_account);
    let mut entropy = OsEntropy;
    let authored = app.friend_authoring().request_with_work(
        device,
        local_authority,
        local.card(),
        peer_card,
        display_name,
        preview,
        work,
        now_ms,
        &mut entropy,
    )?;
    let envelope = authored.delivery.envelope;
    let delivery = deliver_friend_control(
        app,
        endpoint,
        peer_card,
        &envelope,
        &FriendControlBody::Request(authored.request),
        &authored.authority_plan,
        routes,
        now_ms,
        requested_copy_expires_at_ms,
    )
    .await;
    Ok(FriendControlDelivery {
        peer_account: peer_card.unsigned.account_id,
        request_id: authored.request_id,
        delivery_id: envelope.delivery_id,
        packet_id: envelope.packet_id,
        path: delivery.path,
        delivery_state_degraded: delivery.state_degraded,
    })
}

/// Backlog item 7h: the work of `work_bits` a friend request from `sender` to `recipient`
/// carries, solved off the async runtime; none for `0`. A sender solves it before it takes
/// any lock, as it may take half a minute; dropping the future stops the solver.
pub async fn solve_friend_request_work(
    sender: AccountId,
    recipient: AccountId,
    work_bits: u8,
) -> Result<Option<RequestWork>, FriendControlOutboundError> {
    if work_bits == 0 {
        return Ok(None);
    }
    hub_net::solve_request_work(friend_request_work_challenge(sender, recipient), work_bits)
        .await?
        .map(Some)
        .ok_or(FriendControlOutboundError::WorkUnavailable)
}

pub async fn send_friend_accept(
    app: &HubApp,
    node: &LocalDeviceNode,
    request_id: FriendRequestId,
    now_ms: u64,
) -> Result<FriendControlDelivery, FriendControlOutboundError> {
    send_friend_accept_on_endpoint(
        app,
        node.identity(),
        node.endpoint(),
        node.signing_device(),
        request_id,
        now_ms,
    )
    .await
}

pub(crate) async fn send_friend_accept_on_endpoint(
    app: &HubApp,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    device: &hub_crypto::DeviceKeyBundle,
    request_id: FriendRequestId,
    now_ms: u64,
) -> Result<FriendControlDelivery, FriendControlOutboundError> {
    let local_account = identity.account_id();
    let peer_route = pending_peer_card(app, local_account, request_id)?;
    let peer_card = peer_route
        .cards()
        .first()
        .ok_or(FriendControlOutboundError::PendingPeerCardNotSynced)?;
    let peer_account = peer_card.unsigned.account_id;
    let routes = FriendControlRoutes::from_card(peer_card)?;
    let requested_copy_expires_at_ms = mailbox_copy_expiry(now_ms)?;
    let local = app
        .prepared_local_hub_card(now_ms)?
        .ok_or(FriendControlOutboundError::LocalHubCardUnavailable)?;
    let local_authority = app.current_manifest_authority(local.card().unsigned.account_id)?;
    let mut entropy = OsEntropy;
    let authored = app.friend_authoring().accept(
        device,
        local_authority,
        local.card(),
        peer_account,
        request_id,
        now_ms,
        &mut entropy,
    )?;
    let envelope = authored.delivery.envelope;
    let delivery = deliver_friend_control(
        app,
        endpoint,
        peer_card,
        &envelope,
        &FriendControlBody::decision(authored.decision),
        &authored.authority_plan,
        routes,
        now_ms,
        requested_copy_expires_at_ms,
    )
    .await;
    Ok(FriendControlDelivery {
        peer_account,
        request_id,
        delivery_id: envelope.delivery_id,
        packet_id: envelope.packet_id,
        path: delivery.path,
        delivery_state_degraded: delivery.state_degraded,
    })
}

pub(crate) fn pending_peer_card(
    app: &HubApp,
    local_account: AccountId,
    request_id: FriendRequestId,
) -> Result<hub_store::HubCardSnapshot, FriendControlOutboundError> {
    let peer = pending_peer_account(app, local_account, request_id)?;
    app.store()
        .hub_cards()
        .current(peer)?
        .filter(|snapshot| !snapshot.cards().is_empty())
        .ok_or(FriendControlOutboundError::PendingPeerCardNotSynced)
}

pub(crate) fn pending_peer_account(
    app: &HubApp,
    local_account: hub_core::ids::AccountId,
    request_id: FriendRequestId,
) -> Result<hub_core::ids::AccountId, FriendControlOutboundError> {
    let (view, _) = app
        .friend_view(local_account, crate::SettleWait::Wait)
        .map_err(AcceptFriendRequestError::from)?;
    let mut matches = view
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| {
            crate::device_catalog::is_pending_inbound(contact)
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

struct FriendControlDeliveryState {
    path: FriendDeliveryPath,
    state_degraded: bool,
}

impl FriendControlRoutes {
    fn from_card(card: &HubCard) -> Result<Self, hub_net::EndpointHintError> {
        let direct = hub_net::endpoint_addr_from_device_route(
            card.unsigned.iroh_endpoint_id,
            card.unsigned.route.as_ref(),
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

/// How long a friend request or decision waits for its first delivery, directly or to the
/// mailbox. Past it the outbox keeps it and the delivery retry sends it again
/// ([`FriendDeliveryPath::Deferred`]): a peer or a mailbox that does not answer holds the
/// user no longer than this.
pub const FRIEND_CONTROL_SUBMIT_WAIT: Duration = Duration::from_secs(8);

/// [`deliver_friend_control_now`] within [`FRIEND_CONTROL_SUBMIT_WAIT`]; past it the
/// delivery is left to the retry.
#[allow(clippy::too_many_arguments)]
async fn deliver_friend_control(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    peer_card: &HubCard,
    envelope: &PacketEnvelope,
    body: &FriendControlBody,
    authority_plan: &ArtifactAuthorityPagePlan,
    routes: FriendControlRoutes,
    now_ms: u64,
    requested_copy_expires_at_ms: u64,
) -> FriendControlDeliveryState {
    let delivery = deliver_friend_control_now(
        app,
        endpoint,
        peer_card,
        envelope,
        body,
        authority_plan,
        routes,
        now_ms,
        requested_copy_expires_at_ms,
    );
    if let Ok(state) = tokio::time::timeout(FRIEND_CONTROL_SUBMIT_WAIT, delivery).await {
        return state;
    }
    tracing::info!(
        delivery = %crate::latency_trace::Short(envelope.delivery_id.as_bytes()),
        "friend control: no delivery in time, the retry sends it"
    );
    let retry_failed = app
        .store()
        .outbox()
        .record_attempt(
            envelope.delivery_id,
            now_ms,
            RetryPolicy::default().next_retry_at(now_ms, 0, envelope.delivery_id),
        )
        .is_err();
    FriendControlDeliveryState {
        path: FriendDeliveryPath::Deferred,
        state_degraded: retry_failed,
    }
}

#[allow(clippy::too_many_arguments)]
async fn deliver_friend_control_now(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    peer_card: &HubCard,
    envelope: &PacketEnvelope,
    body: &FriendControlBody,
    authority_plan: &ArtifactAuthorityPagePlan,
    routes: FriendControlRoutes,
    now_ms: u64,
    requested_copy_expires_at_ms: u64,
) -> FriendControlDeliveryState {
    if let Some(direct) = routes.direct
        && let Ok(receipt) = FriendRequestClient::new()
            .send(endpoint, direct, body, authority_plan)
            .await
    {
        match app
            .deliveries()
            .apply_receipt_exchange_with_outcome(&receipt, now_ms)
        {
            Ok(_) => {
                return FriendControlDeliveryState {
                    path: FriendDeliveryPath::DirectReceipt,
                    state_degraded: false,
                };
            }
            Err(ApplyReceiptError::RetryLater) => {
                // A mailbox copy would meet the same full window; the retry sends it later.
                let retry_failed = app
                    .store()
                    .outbox()
                    .record_attempt(
                        envelope.delivery_id,
                        now_ms,
                        RetryPolicy::default().next_retry_at(now_ms, 0, envelope.delivery_id),
                    )
                    .is_err();
                return FriendControlDeliveryState {
                    path: FriendDeliveryPath::RetryLater,
                    state_degraded: retry_failed,
                };
            }
            Err(_) => {}
        }
    }

    let mailbox = routes.mailbox;
    let item_id = mailbox_packet_item_id(envelope.packet_id);
    let mut request_id = [0_u8; 16];
    request_id.copy_from_slice(&envelope.packet_id.as_bytes()[..16]);
    let request = MailboxSubmitRequest {
        version: WireVersion::new(),
        friend_submission_secret: peer_card.unsigned.friend_submission_secret.clone(),
        target_inbox_id: peer_card.unsigned.mailbox_inbox_id,
        item_kind: MailboxItemKind::PACKET,
        item_id,
        authority: MailboxItemAuthority {
            version: WireVersion::new(),
            kind: ArtifactKind::PACKET,
            carrier: body.authority().clone(),
        },
        requested_copy_expires_at_ms,
        ext: MailboxSubmitRequestExt {
            wake: Some(crate::supported_friend_content::mailbox_wake_class(
                envelope.kind,
                envelope.content_type.as_str(),
            )),
            ..Default::default()
        },
    };
    let request_id = MailboxRequestId::from_bytes(request_id);
    let item = MailboxItemFrame::Packet(envelope.clone());
    let request = &request;
    let item = &item;
    let mailbox_accepted = retry_mailbox_transport(|| {
        let destination = mailbox.clone();
        async move {
            MailboxClient::new()
                .submit(
                    endpoint,
                    destination,
                    request_id,
                    request,
                    item,
                    authority_plan,
                )
                .await
        }
    })
    .await
    .is_ok_and(|response| response.outcome == MailboxOutcome::ACCEPTED);
    let acknowledgement_failed = mailbox_accepted
        && app
            .store()
            .outbox()
            .record_mailbox_acknowledgement(
                envelope.delivery_id,
                OutboxMailboxCopyState {
                    delivery_revision: envelope.delivery_revision,
                    mailbox_endpoint_id: IrohEndpointId::from_bytes(*mailbox.id.as_bytes()),
                    mailbox_inbox_id: peer_card.unsigned.mailbox_inbox_id,
                    submission_capability_id: derive_friend_submission_capability_id(
                        peer_card.unsigned.friend_submission_secret.clone(),
                    ),
                    acknowledged_at_ms: now_ms,
                    requested_copy_expires_at_ms,
                },
            )
            .is_err();
    let retry_failed = app
        .store()
        .outbox()
        .record_attempt(
            envelope.delivery_id,
            now_ms,
            RetryPolicy::default().next_retry_at(now_ms, 0, envelope.delivery_id),
        )
        .is_err();
    FriendControlDeliveryState {
        path: if mailbox_accepted {
            FriendDeliveryPath::MailboxSubmitted
        } else {
            FriendDeliveryPath::Deferred
        },
        state_degraded: acknowledgement_failed || retry_failed,
    }
}

fn mailbox_copy_expiry(now_ms: u64) -> Result<u64, FriendControlOutboundError> {
    now_ms
        .checked_add(DEFAULT_MAILBOX_COPY_TTL_MS)
        .ok_or(FriendControlOutboundError::MailboxExpiryOverflow)
}

#[derive(Debug, thiserror::Error)]
pub enum FriendControlOutboundError {
    #[error("local HubCard is unavailable; publish hub-key first")]
    LocalHubCardUnavailable,
    #[error("pending friendship request is unavailable")]
    PendingRequestUnavailable,
    #[error("request id matches more than one pending friendship request")]
    AmbiguousPendingRequest,
    #[error("current peer HubCard is unavailable")]
    PeerHubCardUnavailable,
    #[error("the pending request's peer card has not synced to this device yet; retry later")]
    PendingPeerCardNotSynced,
    #[error("mailbox copy expiry overflow")]
    MailboxExpiryOverflow,
    #[error("the proof of work the peer asks could not be made")]
    WorkUnavailable,
    #[error(transparent)]
    Work(#[from] WorkError),
    #[error(transparent)]
    Authoring(Box<AcceptFriendRequestError>),
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    AccountView(#[from] AccountViewCheckpointStoreError),
    #[error(transparent)]
    HubCardStore(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
}

impl From<AcceptFriendRequestError> for FriendControlOutboundError {
    fn from(error: AcceptFriendRequestError) -> Self {
        Self::Authoring(Box::new(error))
    }
}
