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
        Some(peer) => app
            .store()
            .pending_backup_friend(local, peer)
            .map(|row| row.into_iter().collect()),
        None => app.store().pending_backup_friends(local, after, BATCH),
    };
    let rows = match pending {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(?error, "backup friend queue unreadable");
            return;
        }
    };
    let Some(last) = rows.last().map(|row| row.contact.peer_account) else {
        return;
    };
    let now = app
        .message_clock()
        .now_ms(hub_core::time::unix_now_ms_saturating());
    match due_rows(app, local, rows, now, restart) {
        Ok(due) if !due.is_empty() => {
            // RS-5: up to BATCH friends at once, each within REQUEST_DEADLINE: one friend that
            // never answers no longer holds up the others.
            let results = tokio::runtime::Handle::current().block_on(async {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => Vec::new(),
                    results = join_all(due.iter().map(|(row, _)| async move {
                        tokio::time::timeout(
                            REQUEST_DEADLINE,
                            request(app, device, endpoint, local, row),
                        )
                        .await
                        .unwrap_or_else(|_| Err("backup friend request timed out".into()))
                    })) => results,
                }
            });
            for ((row, state), result) in due.iter().zip(results) {
                let peer = row.contact.peer_account;
                let done = result.and_then(|()| {
                    if !cancel.is_cancelled() && *state == Some(ContactState::ACCEPTED) {
                        app.store().remove_pending_backup_friend(local, peer)?;
                    }
                    Ok(())
                });
                if let Err(error) = done {
                    tracing::debug!(%error, ?peer, "backup contact awaits verified friend resync");
                }
            }
        }
        Ok(_) => {}
        Err(error) => tracing::debug!(%error, "backup contacts await verified friend resync"),
    }
    if !cancel.is_cancelled() && only.is_none() {
        app.queue_friend_resync(Check::Backup {
            local,
            after: Some(last),
            restart,
        });
    }
}

/// BKP-03: an ignore a restored backup carried ends once this device holds a row of its own for
/// the account. A request from it inside the ignore's cooldown is ignored here, as the old one
/// was; the projection already listed it ignored.
pub(crate) fn settle_restored_ignores(
    app: &HubApp,
    device: &DeviceKeyBundle,
    checkpoint: &AccountViewCheckpoint,
    local: AccountId,
    only: Option<AccountId>,
) {
    let ignores = match app.store().restored_ignores(local) {
        Ok(ignores) => ignores,
        Err(error) => {
            tracing::warn!(?error, "restored ignores unreadable");
            return;
        }
    };
    let now = app
        .message_clock()
        .now_ms(hub_core::time::unix_now_ms_saturating());
    for (peer, ignored_at) in ignores
        .into_iter()
        .filter(|(peer, _)| only.is_none_or(|only| only == *peer))
    {
        let Some(contact) = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer)
        else {
            continue;
        };
        if let Some(request_id) = contact.request_id.filter(|_| contact.is_pending_inbound())
            && now
                < ignored_at
                    .saturating_add(hub_viewbase::relationship_projection::IGNORE_COOLDOWN_MS)
            && let Err(error) = app
                .friend_private_decisions()
                .ignore(device, peer, request_id, now)
        {
            tracing::warn!(%error, ?peer, "a restored ignore awaits its request's ignore");
            continue;
        }
        if let Err(error) = app.store().forget_restored_ignore(local, peer) {
            tracing::warn!(?error, ?peer, "a restored ignore stays");
        }
    }
}

/// How many recovered friends are re-linked at once.
const BATCH: usize = 8;
/// How long one friend's re-link may take before it waits for its next turn.
const REQUEST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// The rows of `rows` due a request now, each with the friend's state in the account view,
/// marked for their next retry. RS-9: one view load and one blocks read for the whole batch.
/// Blocked or ignored friends leave the queue here.
fn due_rows(
    app: &HubApp,
    local: AccountId,
    rows: Vec<PendingBackupFriend>,
    now: u64,
    restart: bool,
) -> Result<Vec<(PendingBackupFriend, Option<ContactState>)>, ResyncError> {
    let view = app.current_account_view(local)?;
    let blocks = app.store().account_blocks(local)?;
    let mut due = Vec::new();
    for mut row in rows {
        let peer = row.contact.peer_account;
        let state = view
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer)
            .map(|contact| contact.state);
        if matches!(state, Some(ContactState::BLOCKED | ContactState::IGNORED))
            || blocks.contains_key(&peer)
        {
            app.store().remove_pending_backup_friend(local, peer)?;
            continue;
        }
        if row.contact.state != ContactState::ACCEPTED || (!restart && now < row.retry_at_ms) {
            continue;
        }
        row.retry_at_ms = now.saturating_add(300_000);
        app.store().put_pending_backup_friend(local, &row)?;
        due.push((row, state));
    }
    Ok(due)
}

/// Polls every future to completion on this one task (they borrow the worker's state).
async fn join_all<F: std::future::Future>(futures: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut futures: Vec<_> = futures.map(Box::pin).collect();
    let mut outputs: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|context| {
        let mut pending = false;
        for (future, output) in futures.iter_mut().zip(outputs.iter_mut()) {
            if output.is_none() {
                match future.as_mut().poll(context) {
                    std::task::Poll::Ready(value) => *output = Some(value),
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
    outputs.into_iter().flatten().collect()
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
