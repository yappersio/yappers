//! Bounded event-driven re-sync checks and per-peer answer backoff.
use super::*;
pub(super) fn run_check(app: &Arc<HubApp>, device: &DeviceKeyBundle, check: Check) {
    let (local, only, after) = match check {
        Check::Peer(local, peer) => (local, Some(peer), None),
        Check::All(local, after) => (local, None, after),
    };
    let view = match app.friend_view(local, crate::SettleWait::Wait) {
        Ok((view, _)) => view,
        Err(error) => {
            tracing::warn!(%error, "friend re-sync: the account view is unreadable; checked again once it settles");
            let mut awaiting = app
                .friend_resync
                .awaiting_view
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if awaiting.len() < MAX_AWAITING {
                awaiting.insert((local, only));
            }
            return;
        }
    };
    let checkpoint = view.checkpoint();
    let revisions = checkpoint
        .frontier
        .documents
        .as_slice()
        .iter()
        .filter_map(|document| {
            document
                .descriptor
                .relationship
                .as_ref()
                .filter(|pair| pair.owner_account == local)
                .map(|pair| (pair.peer_account, document.revision))
        })
        .collect::<BTreeMap<_, _>>();
    let seen = app
        .friend_resync
        .seen_documents
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut peers = match only {
        Some(peer) => vec![peer],
        None => checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| {
                contact.state == ContactState::ACCEPTED
                    && after.is_none_or(|after| contact.peer_account > after)
                    && may_have_newer_request(
                        revisions.get(&contact.peer_account).copied(),
                        seen.get(&(local, contact.peer_account)).copied(),
                    )
            })
            .map(|contact| contact.peer_account)
            .take(65)
            .collect::<Vec<_>>(),
    };
    drop(seen);
    if peers.len() > 64 {
        peers.truncate(64);
        if let Some(last) = peers.last() {
            app.queue_friend_resync(Check::All(local, Some(*last)));
        }
    }
    for peer in peers {
        match answer_peer(app, device, checkpoint, local, peer) {
            Err(error) => {
                tracing::warn!(%error, "friend re-sync: an accepted friend's request stays unanswered")
            }
            Ok(()) => {
                if let Some(revision) = revisions.get(&peer) {
                    let mut seen = app
                        .friend_resync
                        .seen_documents
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if seen.len() < hub_core::limits::MAX_RELATIONSHIP_PEERS
                        || seen.contains_key(&(local, peer))
                    {
                        seen.insert((local, peer), *revision);
                    }
                }
            }
        }
    }
}

fn answer_peer(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    checkpoint: &AccountViewCheckpoint,
    local: AccountId,
    peer: AccountId,
) -> Result<(), ResyncError> {
    let Some((request_id, requested, history)) = unanswered_request(app, checkpoint, local, peer)?
    else {
        tracing::debug!("friend re-sync: no unanswered request of an accepted friend");
        return Ok(());
    };
    // An accepted friend asking again most likely restored from its words: if this device
    // holds its backup, look its restore locator up now, past the usual wait.
    app.signal_friend_recovery_probe_now(local, peer);
    // Only a request signed by a device the friend's current manifest names; else the
    // manifest is refreshed by the existing path and the request checked when it lands.
    let certificate = requested.certificate.decode()?;
    let current = app
        .store()
        .mailbox()
        .control_authority_snapshot(
            local,
            peer,
            certificate.device_id,
            certificate.device_generation,
        )?
        .is_some_and(|authority| {
            authority.active()
                && !authority.known_revoked()
                && authority.current_device().is_some_and(|device| {
                    device.signing_public_key.as_bytes() == &certificate.signing_key
                })
        });
    if !current {
        tracing::debug!("friend re-sync: the request's device waits for the friend's manifest");
        let mut awaiting = app
            .friend_resync
            .awaiting_manifest
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if awaiting.len() < MAX_AWAITING {
            awaiting.insert((local, peer));
        }
        drop(awaiting);
        app.notify_network_route_peer_changed(local, peer);
        return Ok(());
    }
    if let Some(window_end) = answers_exhausted(&app.friend_resync, local, peer, Instant::now()) {
        tracing::debug!("friend re-sync: this friend's answers wait for the next window");
        requeue_at(app, local, peer, window_end);
        return Ok(());
    }
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let card = app
        .prepared_local_hub_card(now_ms)?
        .ok_or("the local hub card is unavailable")?;
    let authority = app.current_manifest_authority(local)?;
    app.friend_authoring().accept_resync(
        device,
        authority,
        card.card(),
        peer,
        request_id,
        requested,
        history,
        now_ms,
        &mut hub_crypto::OsEntropy,
    )?;
    // Only an answer made counts against the friend's window.
    count_answer(&app.friend_resync, local, peer, Instant::now());
    tracing::info!("friend re-sync: answered an accepted friend's new request");
    app.signal_delivery_retry(local, peer);
    Ok(())
}

/// When `peer` has used its answers in the window as of `now`: the window's end.
pub(super) fn answers_exhausted(
    state: &FriendResyncState,
    local: AccountId,
    peer: AccountId,
    now: Instant,
) -> Option<Instant> {
    let mut answered = state
        .answered
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    answered.retain(|_, (since, _)| now.saturating_duration_since(*since) < PEER_WINDOW);
    answered
        .get(&(local, peer))
        .filter(|(_, count)| *count >= PEER_ANSWERS)
        .map(|(since, _)| *since + PEER_WINDOW)
}

pub(super) fn count_answer(
    state: &FriendResyncState,
    local: AccountId,
    peer: AccountId,
    now: Instant,
) {
    let mut answered = state
        .answered
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let count = &mut answered.entry((local, peer)).or_insert((now, 0)).1;
    *count = count.saturating_add(1);
}

/// Checks `peer` again at `at`, the end of its window; at most one such check is armed per peer.
fn requeue_at(app: &Arc<HubApp>, local: AccountId, peer: AccountId, at: Instant) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    if !app
        .friend_resync
        .requeue_armed
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert((local, peer))
    {
        return;
    }
    let app = Arc::downgrade(app);
    runtime.spawn(async move {
        tokio::time::sleep_until(at).await;
        if let Some(app) = app.upgrade() {
            app.friend_resync
                .requeue_armed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&(local, peer));
            app.schedule_friend_resync(local, peer);
        }
    });
}
