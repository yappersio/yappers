//! Current first contact sends frozen R with no packet or receipt identity.
//! Empty live EOF has no returned/UI meaning; mailbox custody stays independent.
use super::*;
use crate::mailbox::requests::network::RequestNetwork;

/// Sends one explicit request through the existing endpoint and current pinned services.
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
        node.shared_signing_device(),
        peer_card,
        display_name,
        work,
        now_ms,
    )
    .await
}

/// Freezes R/document/intent before either live transport or RequestPut starts.
pub(crate) async fn send_friend_request_on_endpoint(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    device: std::sync::Arc<hub_crypto::DeviceKeyBundle>,
    peer_card: &HubCard,
    display_name: FriendDisplayName,
    work: Option<RequestWork>,
    now_ms: u64,
) -> Result<FriendControlDelivery, FriendControlOutboundError> {
    let local = app
        .prepared_local_hub_card(now_ms)?
        .ok_or(FriendControlOutboundError::LocalHubCardUnavailable)?;
    let account = local.card().unsigned.account_id;
    let authority = app.current_manifest_authority(account)?;
    let authored = app.friend_authoring().request_with_work(
        device.as_ref(),
        authority,
        local.card(),
        peer_card,
        display_name,
        work,
        now_ms,
        &mut OsEntropy,
    )?;
    let resources = app
        .mailbox_resources
        .get(account)
        .map_err(crate::mailbox::requests::network::RequestNetworkError::from)?;
    let catalog = app
        .mailbox_catalog()
        .map_err(crate::mailbox::requests::network::RequestNetworkError::from)?;
    // R carries newly authored reply grants; include them in this foreground publication turn.
    if let Err(error) = Box::pin(crate::mailbox::authority::current::publish(
        app,
        std::sync::Arc::clone(&catalog),
        std::sync::Arc::clone(&resources),
        endpoint,
        std::sync::Arc::clone(&device),
        local.card().clone(),
        now_ms,
    ))
    .await
    {
        tracing::debug!(?error, "request reply grants remain pending");
    }
    let network = RequestNetwork {
        store: app.shared_store(),
        resources,
        sender: &app.mailbox_request_sender,
        endpoint,
        catalog,
        live_body: Some(authored.request.clone()),
    };
    let placed = network
        .opportunity(*authored.request_id.as_bytes(), now_ms)
        .await;
    let (path, degraded) = match placed {
        Ok(report) => (
            if report.committed {
                FriendDeliveryPath::MailboxSubmitted
            } else {
                FriendDeliveryPath::Deferred
            },
            report.pending,
        ),
        Err(error) => {
            tracing::debug!(?error, "frozen friend request remains pending");
            (FriendDeliveryPath::Deferred, true)
        }
    };
    Ok(FriendControlDelivery {
        peer_account: peer_card.unsigned.account_id,
        request_id: authored.request_id,
        delivery_id: None,
        packet_id: None,
        path,
        delivery_state_degraded: degraded,
    })
}
