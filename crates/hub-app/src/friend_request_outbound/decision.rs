//! Foreground acceptance refreshes the requester's latest authority before signing.
//! The resulting decision uses current exact contact placement, never public RequestPut.
use super::*;
use hub_core::friend_invite::FriendInvite;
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
    // Authority acquisition and signing spend the same foreground window as the
    // optional live attempt. Durable retry work survives when that window ends.
    let direct_deadline = tokio::time::Instant::now() + FRIEND_DIRECT_WAIT;
    let account = identity.account_id();
    let peer = pending_peer_account(app, account, request_id)?;
    // This foreground acceptance holds no friend admission lock, so it waits for a
    // relationship publication in flight instead of refusing the read (SW-23).
    let (view, _) = app
        .friend_view(account, crate::SettleWait::Wait)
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
    if request.ext.mailbox.is_some() {
        let invite = FriendInvite::new(&request.discovery())?;
        crate::friend_code_resolution::import_friend_invite_on_endpoint(
            app, endpoint, account, &invite,
        )
        .await?;
    }
    let now_ms =
        now_ms.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
    let catalog = app.mailbox_catalog()?;
    if app
        .store()
        .mailbox()
        .discovery_publication_confirmed(account)?
    {
        crate::mailbox::tickets::prepare_reply_grants(
            true,
            app.store(),
            account,
            peer,
            device.as_ref(),
            |store| catalog.pin(store).map(|pin| pin.service_key()),
        )?;
    }
    let local = app
        .prepared_local_hub_card(now_ms)?
        .ok_or(FriendControlOutboundError::LocalHubCardUnavailable)?;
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
    app.signal_mailbox_work(account);
    let direct_began = std::time::Instant::now();
    let direct = async {
        let destination = crate::delivery_retry::current_peer_delivery_candidates(
            app.store(),
            account,
            peer,
            now_ms,
        )
        .ok()?
        .into_iter()
        .next()?;
        let receipt = hub_net::FriendRequestClient::new()
            .send(
                endpoint,
                destination.destination,
                &hub_net::FriendControlBody::decision(authored.decision.clone()),
                &authored.authority_plan,
            )
            .await
            .ok()?;
        let observed = now_ms
            .saturating_add(u64::try_from(direct_began.elapsed().as_millis()).unwrap_or(u64::MAX));
        match app
            .deliveries()
            .apply_receipt_exchange_with_outcome(&receipt, observed)
            .ok()?
        {
            hub_store::OutboxReceiptApplyOutcome::Applied { .. }
            | hub_store::OutboxReceiptApplyOutcome::AlreadyDelivered { .. } => Some(()),
            hub_store::OutboxReceiptApplyOutcome::SignalDisabled { .. }
            | hub_store::OutboxReceiptApplyOutcome::HistoricalSignal { .. } => None,
        }
    };
    let path = if matches!(
        direct_opportunity(direct_deadline, direct).await,
        Ok(Some(()))
    ) {
        FriendDeliveryPath::DirectReceipt
    } else {
        FriendDeliveryPath::Deferred
    };
    Ok(FriendControlDelivery {
        peer_account: peer,
        request_id,
        delivery_id: Some(delivery.envelope.delivery_id),
        packet_id: Some(delivery.envelope.packet_id),
        path,
        delivery_state_degraded: false,
    })
}
