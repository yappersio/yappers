//! Current first contact sends frozen R with no packet or receipt identity.
//! Empty live EOF has no returned/UI meaning; mailbox custody stays independent.
use super::*;

/// Sends one explicit request through the existing endpoint and current pinned services.
pub async fn send_friend_request(
    app: &HubApp,
    node: &LocalDeviceNode,
    peer_card: &HubCard,
    display_name: FriendDisplayName,
    work: Option<FriendRequestWork>,
    now_ms: u64,
) -> Result<FriendControlDelivery, FriendControlOutboundError> {
    send_friend_request_on_endpoint(
        app,
        node.identity(),
        node.endpoint(),
        node.shared_signing_device(),
        peer_card,
        display_name,
        work,
        now_ms,
    )
    .await
}

/// Freezes R/document/intent before either live transport or RequestPut starts.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn send_friend_request_on_endpoint(
    app: &HubApp,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    device: std::sync::Arc<hub_crypto::DeviceKeyBundle>,
    peer_card: &HubCard,
    display_name: FriendDisplayName,
    work: Option<FriendRequestWork>,
    now_ms: u64,
) -> Result<FriendControlDelivery, FriendControlOutboundError> {
    let peer_account = peer_card.unsigned.account_id;
    let account = identity.account_id();
    // REL-07: a request to someone who already requested you is an acceptance, not a second
    // pending request. The person pressed send, so consent is explicit on this side.
    if let Some(request_id) = crossed_inbound_request(app, account, peer_account)? {
        let delivery =
            send_friend_accept_on_endpoint(app, identity, endpoint, device, request_id, now_ms)
                .await?;
        tracing::info!(
            peer = %crate::latency_trace::Short(peer_account.as_bytes()),
            "friend request: crossing request accepted"
        );
        return Ok(delivery);
    }
    let mut direct_deadline = tokio::time::Instant::now() + FRIEND_DIRECT_WAIT;
    let local = app
        .prepared_local_hub_card(now_ms)?
        .ok_or(FriendControlOutboundError::LocalHubCardUnavailable)?;
    let authority = app.current_manifest_authority(account)?;
    let mut authored = app.friend_authoring().request_with_work(
        device.as_ref(),
        authority,
        local.card(),
        peer_card,
        display_name,
        work,
        // The person pressed send: a request still pending is renewed (test 0.0.1 #62).
        true,
        now_ms,
        &mut OsEntropy,
    )?;
    app.signal_mailbox_work(account);
    // F9: a pending request sent again as it is keeps its own id, so the work solved for a
    // fresh one does not fit it: it is solved again for the kept request, and the direct
    // opportunity starts after that.
    if let Some(work) = work
        && *authored.request_id.as_bytes() != work.request_id
    {
        let request = authored.request.request.decode()?;
        authored.request.ext.work = Some(
            super::solve_kept_request_work(
                account,
                peer_card.unsigned.account_id,
                &request.request_id,
                request.created_at,
                work.bits,
            )
            .await?,
        );
        direct_deadline = tokio::time::Instant::now() + FRIEND_DIRECT_WAIT;
    }
    let direct = async {
        let destination = crate::delivery_retry::current_peer_delivery_candidates(
            app.store(),
            account,
            peer_card.unsigned.account_id,
            now_ms,
        )
        .ok()?
        .into_iter()
        .next()?;
        hub_net::FriendRequestClient::new()
            .send_request(endpoint, destination.destination, &authored.request)
            .await
            .ok()
    };
    let delivered = matches!(
        direct_opportunity(direct_deadline, direct).await,
        Ok(Some(()))
    );
    // R's empty EOF carries no authenticated admission receipt, but it only comes once the
    // friend's device kept R, so the request reached it (test 0.0.1 #52). Else the path says
    // whether the mailbox already holds a copy, which the mailbox worker sends meanwhile.
    let path = if delivered {
        FriendDeliveryPath::DirectDelivered
    } else if mailbox_copy_committed(app, account, authored.request_id) {
        FriendDeliveryPath::MailboxSubmitted
    } else if authored.request.request.decode()?.ext.direct_card.is_some() {
        FriendDeliveryPath::DirectOnly
    } else {
        FriendDeliveryPath::Deferred
    };
    tracing::info!(
        peer = %crate::latency_trace::Short(peer_card.unsigned.account_id.as_bytes()),
        path = ?path,
        "friend request: sent"
    );
    Ok(FriendControlDelivery {
        peer_account: peer_card.unsigned.account_id,
        request_id: authored.request_id,
        delivery_id: None,
        packet_id: None,
        path,
        delivery_state_degraded: false,
    })
}

/// The peer's pending request this account would answer by sending its own.
fn crossed_inbound_request(
    app: &HubApp,
    account: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
) -> Result<Option<FriendRequestId>, FriendControlOutboundError> {
    let (view, _) = app
        .friend_view(account, crate::SettleWait::Wait)
        .map_err(AcceptFriendRequestError::from)?;
    Ok(view
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .filter(|contact| {
            contact.state == hub_core::wire::ContactState::PENDING
                && contact.is_pending_inbound()
                && contact
                    .requested
                    .as_ref()
                    .is_some_and(|requested| requested.event_account == peer)
        })
        .and_then(|contact| contact.request_id))
}

/// Whether a mailbox already committed a copy of the request (any destination store).
fn mailbox_copy_committed(
    app: &HubApp,
    account: hub_core::ids::AccountId,
    request_id: FriendRequestId,
) -> bool {
    use hub_core::mailbox::storage_types::client_request::RequestDeliveryState;
    let Ok(Some(intent)) = app
        .store()
        .mailbox()
        .request_intent(account, *request_id.as_bytes())
    else {
        return false;
    };
    intent.destinations.as_slice().iter().any(|destination| {
        destination
            .decode()
            .is_ok_and(|destination| destination.state == RequestDeliveryState::COMMITTED)
    })
}
