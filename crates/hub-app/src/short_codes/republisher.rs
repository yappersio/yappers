//! The task that keeps every kept code published (see the parent module doc).

use super::*;

/// Republishes every kept code of `app` through `registry` every
/// [`SHORT_CODE_REPUBLISH_EVERY`], at once first, until `cancel` fires, the
/// friend codes following the account's HubCard (see the module doc): each
/// pass makes the current card's invite with the signing device `device`
/// holds, and a device sent there -- the network started again -- runs a
/// pass for the friend codes alone at once, which publishes them only when
/// their invite changed. So does a check of the work asked of strangers, as
/// requests arrive and, while work is asked, as the account's projection
/// changes, which publishes them only when the level changed.
pub fn spawn_short_code_republisher(
    app: Arc<HubApp>,
    registry: Arc<dyn ShortCodeRegistry>,
    mut device: watch::Receiver<Arc<DeviceKeyBundle>>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut every_code = true;
        let mut device_open = true;
        let mut next_periodic_pass = Instant::now();
        let mut retry_at: Option<Instant> = None;
        let mut retry_keys = Vec::new();
        let mut retry_all = false;
        let mut retry_delay = SHORT_CODE_RETRY_INITIAL;
        let mut retries = 0_u32;
        let mut invalidations = app.subscribe_state_invalidations();
        let mut invalidations_open = true;
        loop {
            let periodic = every_code && Instant::now() >= next_periodic_pass;
            if periodic {
                next_periodic_pass = Instant::now() + SHORT_CODE_REPUBLISH_EVERY;
                retries = 0;
                retry_delay = SHORT_CODE_RETRY_INITIAL;
            }
            let only = if every_code && !periodic && !retry_all {
                Some(retry_keys.as_slice())
            } else {
                None
            };
            let pass = if let Some(now_ms) = republish_now_ms() {
                let signer = Arc::clone(&device.borrow_and_update());
                tokio::select! {
                    () = cancel.cancelled() => return,
                    pass = republish_pass(&app, registry.as_ref(), &signer, every_code, only, now_ms) => pass,
                }
            } else {
                tracing::warn!("short codes: the republisher clock is unavailable");
                RepublishPass {
                    retry_all: true,
                    failed_keys: Vec::new(),
                }
            };
            let failed = pass.retry_all || !pass.failed_keys.is_empty();
            if every_code {
                retry_all = pass.retry_all;
                retry_keys = pass.failed_keys;
            } else {
                retry_all |= pass.retry_all;
                for key in pass.failed_keys {
                    if !retry_keys.contains(&key) {
                        retry_keys.push(key);
                    }
                }
            }
            if failed {
                let due = Instant::now() + retry_delay;
                retry_at = Some(if every_code {
                    due
                } else {
                    retry_at.map_or(due, |prior| prior.min(due))
                });
                // Device notifications cannot age another code's backoff.
                // Advance it only after actually retrying the pending codes.
                if every_code {
                    retry_delay = (retry_delay * 2).min(SHORT_CODE_RETRY_MAX);
                    retries += 1;
                    if retries > SHORT_CODE_RETRIES {
                        retry_at = None;
                    }
                }
            } else if every_code {
                retry_at = None;
                retry_delay = SHORT_CODE_RETRY_INITIAL;
                retries = 0;
            }
            let next_pass =
                retry_at.map_or(next_periodic_pass, |retry| retry.min(next_periodic_pass));
            every_code = loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return,
                    () = tokio::time::sleep_until(next_pass) => break true,
                    changed = device.changed(), if device_open => {
                        device_open = changed.is_ok();
                        break false;
                    }
                    () = app.friend_request_window_changed() => break false,
                    // REL-19: a short code published for someone waiting wrote today's record
                    // day only; the other days it owes go out now, off that caller's path.
                    () = app.short_code_state().owed.ready() => {
                        app.short_code_state().owed.publish(registry.as_ref()).await;
                    }
                    // #10: an answered request frees the window, so the level may fall; with no
                    // work asked, only a request (signalled above) can change it.
                    received = invalidations.recv(),
                    if invalidations_open && app.published_friend_request_work_bits() > 0 => {
                        match received {
                            Ok(invalidation)
                                if !invalidation
                                    .scopes
                                    .as_ref()
                                    .contains(&crate::StateInvalidationScope::AccountProjection) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                invalidations_open = false;
                            }
                            _ => break false,
                        }
                    }
                }
            };
        }
    })
}

pub(super) struct RepublishPass {
    failed_keys: Vec<KeptKey>,
    retry_all: bool,
}

/// One pass of [`spawn_short_code_republisher`]: the friend codes follow the
/// current card, made with `device`; then every kept code (or those in
/// `only`) is published again when `every_code`, else the friend codes
/// alone when their invite or the work they ask changed.
pub(super) async fn republish_pass(
    app: &Arc<HubApp>,
    registry: &dyn ShortCodeRegistry,
    device: &DeviceKeyBundle,
    every_code: bool,
    only: Option<&[KeptKey]>,
    now_ms: u64,
) -> RepublishPass {
    // Decision 2026-11-22: requests unanswered past their lifetime leave the pending window, so
    // the level the codes publish below already reflects it.
    match crate::run_store_work(|| {
        app.friend_private_decisions()
            .expire_unanswered_requests(device, now_ms)
    }) {
        Ok(0) => {}
        Ok(expired) => tracing::info!(expired, "friend requests: unanswered requests expired"),
        Err(error) => tracing::debug!(?error, "friend requests: the expiry pass was deferred"),
    }
    let codes = app.short_codes();
    let mut pass = RepublishPass {
        failed_keys: Vec::new(),
        retry_all: false,
    };
    // A pass of every code readies the short friend code before anyone asks
    // for it; the pass then publishes it first.
    if every_code && let Err(error) = codes.make_friend_code(device, now_ms) {
        tracing::warn!(?error, "short codes: no friend code could be made ahead");
    }
    let followed = match codes.follow_current_card(device, now_ms) {
        Ok(changed) => changed,
        Err(error) => {
            tracing::warn!(
                ?error,
                "short codes: the friend codes did not follow the card"
            );
            match codes.has_friend_codes() {
                Ok(true) => pass.failed_keys.push(KeptKey::Friend),
                _ => pass.retry_all = true,
            }
            false
        }
    };
    if every_code && let Err(error) = codes.make_member_code(now_ms) {
        tracing::warn!(?error, "short codes: no member code could be made ahead");
    }
    let work_changed = !every_code && matches!(codes.friend_work_changed(), Ok(true));
    let held_for_ms = u64::try_from(SHORT_CODE_REPUBLISH_EVERY.as_millis()).unwrap_or(u64::MAX);
    let republished = if every_code {
        codes
            .republish_selected(registry, now_ms, only, held_for_ms)
            .await
    } else if followed || work_changed {
        codes
            .republish_selected(
                registry,
                now_ms,
                Some([KeptKey::Friend].as_slice()),
                held_for_ms,
            )
            .await
    } else {
        Ok((ShortCodeRepublishReport::default(), Vec::new()))
    };
    match republished {
        Ok((_, failed_keys)) => {
            for key in failed_keys {
                if !pass.failed_keys.contains(&key) {
                    pass.failed_keys.push(key);
                }
            }
        }
        Err(error) => {
            tracing::warn!(?error, "short codes: republishing failed");
            if every_code || !matches!(codes.has_friend_codes(), Ok(true)) {
                pass.retry_all = true;
            } else if !pass.failed_keys.contains(&KeptKey::Friend) {
                pass.failed_keys.push(KeptKey::Friend);
            }
        }
    }
    // The record days this pass's short codes owe after today's (REL-19), and any an earlier
    // write left owed.
    app.short_code_state().owed.publish(registry).await;
    pass
}

pub(super) fn republish_now_ms() -> Option<u64> {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    u64::try_from(elapsed.as_millis()).ok()
}
