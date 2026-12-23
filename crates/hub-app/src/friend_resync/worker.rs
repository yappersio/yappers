//! Bounded event-driven re-sync checks and per-peer answer backoff.
use super::*;
pub(super) fn run_check(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    endpoint: &hub_net::IrohEndpoint,
    cancel: &CancellationToken,
    check: Check,
) {
    let (local, only, after) = match check {
        Check::Backup {
            local,
            after,
            restart,
        } => {
            super::backup::run_one(app, device, endpoint, cancel, local, after, None, restart);
            return;
        }
        Check::BackupPeer {
            local,
            peer,
            restart,
        } => {
            super::backup::run_one(
                app,
                device,
                endpoint,
                cancel,
                local,
                None,
                Some(peer),
                restart,
            );
            return;
        }
        Check::RemovalCutoffs {
            local,
            removal,
            peers,
        } => {
            crate::relationship_freeze_evidence::send_removal_cutoffs(
                app, device, local, removal, &peers, cancel,
            );
            return;
        }
        Check::Peer(local, peer) => (local, Some(peer), None),
        Check::All(local, after) => (local, None, after),
    };
    let view = match app.friend_view(local, crate::SettleWait::Wait) {
        Ok((view, _)) => view,
        Err(error) => {
            tracing::warn!(%error, "friend re-sync: the account view is unreadable; checked again once it settles");
            super::park_view(&app.friend_resync, local, only);
            return;
        }
    };
    let checkpoint = view.checkpoint();
    if after.is_none() {
        super::backup::settle_restored_ignores(app, device, checkpoint, local, only);
    }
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
    if only.is_none() {
        let pending = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| {
                // The inbound request may be hidden behind a newer outgoing display row; the
                // validated view still counts it, so its crossing is settled too.
                contact.state == ContactState::PENDING
                    && view.has_pending_inbound(contact.peer_account)
                    && after.is_none_or(|after| contact.peer_account > after)
            })
            .map(|contact| contact.peer_account)
            .collect::<Vec<_>>();
        for peer in pending {
            if cancel.is_cancelled() {
                return;
            }
            if let Err(error) = settle_crossed_request(app, device, checkpoint, local, peer) {
                tracing::warn!(%error, "friend re-sync: a crossed request stays open");
            }
        }
    }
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
            .take(2)
            .collect::<Vec<_>>(),
    };
    drop(seen);
    if peers.len() > 1 {
        peers.truncate(1);
        if let Some(last) = peers.last() {
            app.queue_friend_resync(Check::All(local, Some(*last)));
        }
    }
    if only.is_none() && after.is_none() {
        // At the start: a removal whose older friendship was not ended before the last stop.
        // It hides that friendship, so no accepted contact leads here.
        let accepted = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contact.state == ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .collect::<BTreeSet<_>>();
        peers.extend(revisions.keys().copied().filter(|peer| {
            !accepted.contains(peer)
                && crate::relationship_authoring::pair_holds_removal(app, local, *peer, None)
                    .unwrap_or(true)
        }));
    }
    for peer in peers {
        if cancel.is_cancelled() {
            break;
        }
        // Whatever the contact shows: a removal hides the older friendship that still stands.
        match app.friend_private_decisions().end_outlived_friendships(
            device,
            local,
            peer,
            hub_core::time::unix_now_ms_saturating(),
        ) {
            // The friendship is over: no request of before it is answered.
            Ok(ended) if ended > 0 => {
                tracing::info!(
                    ended,
                    "friend re-sync: a removal ended an older friendship too"
                );
                continue;
            }
            Ok(_) => {}
            Err(error) => {
                // Answering now could retire the removal, the only sign of what is owed.
                tracing::warn!(%error, "friend re-sync: a removed friend's older friendship stays; tried again");
                requeue_at(app, local, peer, Instant::now() + OUTLIVED_RETRY);
                continue;
            }
        }
        if let Err(error) = settle_crossed_request(app, device, checkpoint, local, peer) {
            tracing::warn!(%error, "friend re-sync: a crossed request stays open");
        }
        match answer_peer(app, device, endpoint, cancel, checkpoint, local, peer) {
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

/// REL-07: a request from `peer` that crossed with this account's own pending request is an
/// acceptance. Authoring it here settles both sides as one friendship.
fn settle_crossed_request(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    checkpoint: &AccountViewCheckpoint,
    local: AccountId,
    peer: AccountId,
) -> Result<(), ResyncError> {
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let Some((request_id, requested)) = crossed_request(app, checkpoint, local, peer, now_ms)?
    else {
        return Ok(());
    };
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
        None,
        now_ms,
        &mut hub_crypto::OsEntropy,
    )?;
    tracing::info!("friend re-sync: crossed requests settled as one friendship");
    app.signal_delivery_retry(local, peer);
    Ok(())
}

fn answer_peer(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    endpoint: &hub_net::IrohEndpoint,
    cancel: &CancellationToken,
    checkpoint: &AccountViewCheckpoint,
    local: AccountId,
    peer: AccountId,
) -> Result<(), ResyncError> {
    let Some((request_id, requested, _)) = unanswered_request(app, checkpoint, local, peer)? else {
        tracing::debug!("friend re-sync: no unanswered request of an accepted friend");
        return Ok(());
    };
    refresh_requester(app, endpoint, local, &requested, cancel)?;
    let (view, _) = app.friend_view(local, crate::SettleWait::Wait)?;
    let Some((current_id, current, history)) =
        unanswered_request(app, view.checkpoint(), local, peer)?
    else {
        return Ok(());
    };
    if current_id != request_id || current != requested || cancel.is_cancelled() {
        return Ok(());
    }
    // An accepted friend asking again most likely restored from its words: if this device
    // holds its backup, look its restore locator up now, past the usual wait.
    app.signal_friend_recovery_probe_now(local, peer);
    // Only a request signed by a device the friend's current manifest names; else the
    // manifest is refreshed by the existing path and the request checked when it lands.
    let certificate =
        hub_crypto::mailbox::verify_live_request_signature(&requested, requested.recipient)?;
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
                && authority
                    .current_device()
                    .is_some_and(|device| device.signing_public_key == certificate.signing_key)
        });
    if !current {
        tracing::debug!("friend re-sync: the request's device waits for the friend's manifest");
        super::park_manifest(&app.friend_resync, local, peer);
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
    if !arm_requeue(&app.friend_resync, local, peer, at, Instant::now()) {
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

/// Arms `peer`'s end-of-window check at `at` unless one is armed; answers whether it armed. One
/// armed check whose time passed [`LOST_REQUEUE_AFTER`] ago without firing (its task was
/// dropped) no longer counts.
pub(super) fn arm_requeue(
    state: &FriendResyncState,
    local: AccountId,
    peer: AccountId,
    at: Instant,
    now: Instant,
) -> bool {
    let mut armed = state
        .requeue_armed
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if armed
        .get(&(local, peer))
        .is_some_and(|fires| now < *fires + LOST_REQUEUE_AFTER)
    {
        return false;
    }
    armed.insert((local, peer), at);
    true
}

fn refresh_requester(
    app: &HubApp,
    endpoint: &hub_net::IrohEndpoint,
    local: AccountId,
    request: &RequestPlain,
    cancel: &CancellationToken,
) -> Result<(), ResyncError> {
    let discovery = request.discovery();
    let invite = hub_core::friend_invite::FriendInvite::new(&discovery)?;
    // This owned blocking job is joined at shutdown; cancellation also ends its bounded I/O.
    tokio::runtime::Handle::current().block_on(async {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err("friend re-sync stopped".into()),
            result = tokio::time::timeout(
                crate::mailbox::fetch::MAX_FETCH_TIME,
                crate::friend_code_resolution::import_friend_invite_on_endpoint(
                    app, endpoint, local, &invite,
                ),
            ) => result
                .map_err(|_| "friend re-sync authority deadline".into())
                .and_then(|imported| imported.map(|_| ()).map_err(Into::into)),
        }
    })
}
