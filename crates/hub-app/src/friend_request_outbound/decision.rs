//! Foreground acceptance refreshes the requester's latest authority before signing.
//! The resulting decision uses current exact contact placement, never public RequestPut.
use super::*;
use hub_core::{friend_invite::FriendInvite, mailbox::request::FriendDiscovery};
use std::sync::Arc;

/// Accepts an inbound node from any current recipient device on its existing endpoint.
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
        node.shared_signing_device(),
        request_id,
        now_ms,
    )
    .await
}

/// Refreshes complete latest requester authority, then atomically authors the
/// signed acceptance, reply ticket and first decision's document/outbox intent.
pub(crate) async fn send_friend_accept_on_endpoint(
    app: &HubApp,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    request_id: FriendRequestId,
    now_ms: u64,
) -> Result<FriendControlDelivery, FriendControlOutboundError> {
    let began = std::time::Instant::now();
    let account = identity.account_id();
    let peer = pending_peer_account(app, account, request_id)?;
    let (view, _) = app
        .friend_view(account, crate::SettleWait::Skip)
        .map_err(AcceptFriendRequestError::from)?;
    let node = view
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer && contact.request_id == Some(request_id))
        .and_then(|contact| contact.requested.as_ref())
        .ok_or(FriendControlOutboundError::PendingRequestUnavailable)?;
    let request = app
        .store()
        .relationships()
        .requested_node(account, peer, node.event_id)
        .map_err(AcceptFriendRequestError::from)?
        .ok_or(FriendControlOutboundError::PendingRequestUnavailable)?
        .decode()?;
    let discovery = FriendDiscovery {
        account_id: request.sender,
        name: request.name.clone(),
        bootstrap: request.sender_bootstrap.clone(),
        authority: request.authority.clone(),
        ext: Default::default(),
    };
    let invite = FriendInvite::new(&discovery)?;
    let resolved = crate::friend_code_resolution::import_friend_invite_on_endpoint(
        app, endpoint, account, &invite,
    )
    .await?;
    let now_ms =
        now_ms.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
    let peer_card = resolved.imported().card();
    let catalog = app.mailbox_catalog()?;
    crate::mailbox::tickets::prepare_reply_grants(
        app.store(),
        account,
        peer,
        device.as_ref(),
        |store| catalog.pin(store).map(|pin| pin.service_key()),
    )?;
    let local = app
        .prepared_local_hub_card(now_ms)?
        .ok_or(FriendControlOutboundError::LocalHubCardUnavailable)?;
    if let Err(error) =
        Box::pin(app.publish_prepared_authority(identity, endpoint, &device, &local, now_ms)).await
    {
        tracing::debug!(?error, "acceptance reply grants remain pending");
    }
    let authored = app.friend_authoring().accept(
        device.as_ref(),
        app.current_manifest_authority(account)?,
        local.card(),
        peer,
        request_id,
        now_ms,
        &mut OsEntropy,
    )?;
    let delivery = &authored.delivery;
    app.signal_delivery_retry_for_new_work(account, peer);
    let work = async {
        if let Ok(destination) = hub_net::endpoint_addr_from_device_route(
            peer_card.unsigned.iroh_endpoint_id,
            peer_card.unsigned.route.as_ref(),
        ) {
            let body = FriendControlBody::decision(authored.decision.clone());
            if let Ok(receipt) = FriendRequestClient::new()
                .send(endpoint, destination, &body, &authored.authority_plan)
                .await
                && app
                    .deliveries()
                    .apply_receipt_exchange_with_outcome(&receipt, now_ms)
                    .is_ok_and(|outcome| receipt::current_delivery_evidence(&outcome))
            {
                return (FriendDeliveryPath::DirectReceipt, false);
            }
        }
        match app
            .delivery_retry()
            .place_control_copy(endpoint, Arc::clone(&device), delivery, now_ms)
            .await
        {
            Ok(crate::delivery_retry::ControlPlacement::Committed) => {
                (FriendDeliveryPath::MailboxSubmitted, false)
            }
            Ok(crate::delivery_retry::ControlPlacement::Pending) => {
                (FriendDeliveryPath::Deferred, false)
            }
            Err(error) => {
                tracing::debug!(?error, "first decision placement remains pending");
                (FriendDeliveryPath::Deferred, true)
            }
        }
    };
    let (path, degraded) = tokio::time::timeout(FRIEND_CONTROL_SUBMIT_WAIT, work)
        .await
        .unwrap_or((FriendDeliveryPath::Deferred, false));
    if app
        .complete_mailbox_sends(endpoint, account, Arc::clone(&device))
        .await
        .is_err()
    {
        tracing::debug!("acceptance ticket follow-up remains durable and pending");
    }
    Ok(FriendControlDelivery {
        peer_account: peer,
        request_id,
        delivery_id: Some(delivery.envelope.delivery_id),
        packet_id: Some(delivery.envelope.packet_id),
        path,
        delivery_state_degraded: degraded,
    })
}
