//! Bounded recovery-list work shares the existing friend resync owner and its shutdown fence.
use super::*;
use hub_core::{
    codec::CanonicalBytes, friend_invite::FriendInvite, mailbox::request::FriendDiscovery,
    wire::ContactState,
};
use hub_store::PendingBackupFriend;

#[allow(clippy::too_many_arguments)]
pub(super) fn run_one(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    endpoint: &hub_net::IrohEndpoint,
    cancel: &CancellationToken,
    local: AccountId,
    after: Option<AccountId>,
    only: Option<AccountId>,
    restart: bool,
) {
    let pending = match only {
        Some(peer) => app.store().pending_backup_friend(local, peer),
        None => app
            .store()
            .pending_backup_friends(local, after, 1)
            .map(|rows| rows.into_iter().next()),
    };
    let row = match pending {
        Ok(row) => row,
        Err(error) => {
            tracing::warn!(?error, "backup friend queue unreadable");
            return;
        }
    };
    let Some(mut row) = row else { return };
    let peer = row.contact.peer_account;
    let now = app
        .message_clock()
        .now_ms(hub_core::time::unix_now_ms_saturating());
    let result = (|| -> Result<(), ResyncError> {
        let view = app.current_account_view(local)?;
        let state = view
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer)
            .map(|contact| contact.state);
        if matches!(state, Some(ContactState::BLOCKED | ContactState::IGNORED))
            || app.store().account_blocks(local)?.contains_key(&peer)
        {
            app.store().remove_pending_backup_friend(local, peer)?;
            return Ok(());
        }
        if row.contact.state != ContactState::ACCEPTED || (!restart && now < row.retry_at_ms) {
            return Ok(());
        }
        row.retry_at_ms = now.saturating_add(300_000);
        app.store().put_pending_backup_friend(local, &row)?;
        tokio::runtime::Handle::current().block_on(async {
            tokio::select! {
                biased;
                () = cancel.cancelled() => Ok(()),
                result = request(app, device, endpoint, local, &row) => result,
            }
        })?;
        if !cancel.is_cancelled() && state == Some(ContactState::ACCEPTED) {
            app.store().remove_pending_backup_friend(local, peer)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        tracing::debug!(%error, ?peer, "backup contact awaits verified friend resync");
    }
    if !cancel.is_cancelled() && only.is_none() {
        app.queue_friend_resync(Check::Backup {
            local,
            after: Some(peer),
            restart,
        });
    }
}

async fn request(
    app: &HubApp,
    device: &DeviceKeyBundle,
    endpoint: &hub_net::IrohEndpoint,
    local: AccountId,
    row: &PendingBackupFriend,
) -> Result<(), ResyncError> {
    let peer = row.contact.peer_account;
    let discovery = match app.store().mailbox().request_discovery(local, peer)? {
        Some(discovery) => discovery,
        None => recovery_discovery(endpoint, row).await?,
    };
    if discovery.decode()?.account_id != peer {
        return Err("backup discovery names another peer".into());
    }
    let invite = FriendInvite::new(&discovery.decode()?)?;
    let imported = crate::friend_code_resolution::import_friend_invite_on_endpoint(
        app, endpoint, local, &invite,
    )
    .await?;
    let now = app
        .message_clock()
        .now_ms(hub_core::time::unix_now_ms_saturating());
    let local_card = app
        .prepared_local_hub_card(now)?
        .ok_or("local card unavailable")?;
    let authority = app.current_manifest_authority(local)?;
    let name = app
        .current_account_view(local)?
        .snapshot
        .id_body
        .profile
        .as_ref()
        .map(|profile| profile.display_name.as_str().to_owned())
        .unwrap_or_else(|| "Restored account".to_owned());
    let authored = app.friend_authoring().request(
        device,
        authority,
        local_card.card(),
        imported.imported().card(),
        hub_core::friend::FriendDisplayName::new(name)?,
        now,
        &mut hub_crypto::OsEntropy,
    )?;
    app.signal_mailbox_work(local);
    // The ordinary request intent owns retries; a returning peer's normal resync answer
    // supplies a signed acceptance. The recovery list itself grants no consent.
    let destination = hub_net::IrohEndpointAddr::new(iroh::EndpointId::from_bytes(
        imported
            .imported()
            .card()
            .unsigned
            .iroh_endpoint_id
            .as_bytes(),
    )?);
    let _ = hub_net::FriendRequestClient::new()
        .send_request(endpoint, destination, &authored.request)
        .await;
    Ok(())
}

async fn recovery_discovery(
    endpoint: &hub_net::IrohEndpoint,
    row: &PendingBackupFriend,
) -> Result<CanonicalBytes<FriendDiscovery, 2302>, ResyncError> {
    for request in row.requests.as_slice() {
        let destination = hub_net::IrohEndpointAddr::new(iroh::EndpointId::from_bytes(
            request.unsigned.service_endpoint_id.as_bytes(),
        )?);
        if let Ok(history) = hub_net::friend_recovery::FriendRecoveryClient::new()
            .fetch_recovery_closure(endpoint, destination, request)
            .await
            && let Some(discovery) = &history.snapshot().ext.friend_discovery
            && discovery.decode()?.account_id == row.contact.peer_account
        {
            return Ok(discovery.clone());
        }
    }
    Err("friend discovery not available yet".into())
}
