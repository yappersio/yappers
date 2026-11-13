//! One cancellable restore journal owner tracks retries, temporary transports
//! and guarded progress. No source or packet callback creates a second owner.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;

/// The pause before the next attempt after one that listened through a whole
/// locator lifetime: the attempt itself took that long, and the next one
/// publishes a fresh locator, so friends find the restore at any time.
const LOCATOR_RENEW_DELAY: Duration = Duration::from_secs(1);

/// Existing runtime resources transferred once into the spawned journal owner.
pub(super) struct Input {
    /// Existing application, store and per-account resources.
    pub(super) app: Arc<crate::HubApp>,
    /// Already opened credentials of the same journal attempt.
    pub(super) keys: Arc<RestoreCredentials>,
    /// Durable progress selected before spawning.
    pub(super) status: hub_store::AccountRestoreJournalStatus,
    /// Existing privacy/relay transport mode.
    pub(super) mode: EndpointMode,
    /// Existing application owner generation.
    pub(super) owner: u64,
    /// Existing lifetime cancellation fence.
    pub(super) cancel: CancellationToken,
    /// Existing local progress channel.
    pub(super) sender: watch::Sender<AccountRestoreStatus>,
    /// Shared tracked endpoint for cancellation and test handoff checks.
    pub(super) transport: Arc<Mutex<Option<IrohEndpoint>>>,
}

/// Checks the existing owner generation and cancellation fence.
pub(super) fn owned(app: &crate::HubApp, owner: u64, cancel: &CancellationToken) -> bool {
    !cancel.is_cancelled() && app.account_restore.owner.load(Ordering::Acquire) == owner
}

/// Publishes progress only while the same restore owner remains current.
pub(super) fn publish(
    app: &crate::HubApp,
    sender: &watch::Sender<AccountRestoreStatus>,
    status: hub_store::AccountRestoreJournalStatus,
    owner: u64,
    cancel: &CancellationToken,
) {
    let _slot = app
        .account_restore
        .cancel
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !owned(app, owner, cancel) {
        let mut stopped: AccountRestoreStatus = status.into();
        stopped.retrying = false;
        sender.send_replace(stopped);
        return;
    }
    let mut projected: AccountRestoreStatus = status.clone().into();
    projected.retrying &= !cancel.is_cancelled();
    sender.send_replace(projected);
    let _ = app.publish_state_invalidation(
        status.account_id,
        [crate::StateInvalidationScope::AccountProjection],
    );
}

/// Drives the existing retry/status lifetime with one tracked temporary endpoint.
pub(super) async fn run(input: Input) {
    let Input {
        app,
        keys,
        mut status,
        mode,
        owner,
        cancel,
        sender,
        transport,
    } = input;
    let router = Arc::new(Mutex::new(None::<hub_net::HubRouter>));
    let mut failures = 0_u32;
    // #179: "Start empty" retries a waiting restore at once.
    let mut start_empty = app.account_restore.start_empty.subscribe();
    while owned(&app, owner, &cancel) {
        let mut listened = false;
        let before = app
            .store()
            .mailbox()
            .recovery_download_progress(status.account_id)
            .ok();
        let attempt = tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            result = activation::attempt(Attempt {
                app: &app, keys: &keys, status: &mut status, mode, owner,
                cancel: &cancel, sender: &sender, transport: &transport,
                router: &router, listened: &mut listened,
            }) => result,
        };
        close_attempt(&app, &router, &transport).await;
        match attempt {
            Ok(()) => break,
            Err(reason) => {
                // Finalization can commit a newer journal generation before slot admission fails.
                let Ok(Some(current)) = with_owned(&app, owner, &cancel, || {
                    app.store().pending_account_restore()
                }) else {
                    break;
                };
                status = current;
                if status.phase == Phase::Ready {
                    publish(&app, &sender, status.clone(), owner, &cancel);
                    break;
                }
                // An attempt that listened through its whole locator lifetime waited already;
                // the next one renews the locator at once, so the restore stays findable.
                let progressed = before.is_some_and(|before| {
                    app.store()
                        .mailbox()
                        .recovery_download_progress(status.account_id)
                        .is_ok_and(|after| after > before)
                });
                let delay = if listened || progressed {
                    failures = 0;
                    LOCATOR_RENEW_DELAY
                } else {
                    failures = failures.saturating_add(1);
                    super::restore_retry_delay(failures)
                };
                let at = unix_now_ms_saturating()
                    .saturating_add(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX));
                if !owned(&app, owner, &cancel) {
                    break;
                }
                let permanent = super::permanent_reason(reason)
                    || (app.store().local_identity().ok().flatten().is_some()
                        && failures >= MAX_AUTOMATIC_RESTORE_ATTEMPTS);
                match with_owned(&app, owner, &cancel, || {
                    app.store().update_account_restore(
                        status.attempt_generation,
                        Phase::Incomplete,
                        Some(reason),
                        (!permanent).then_some(at),
                        !permanent,
                    )
                }) {
                    Ok(next) => {
                        status = next;
                        publish(&app, &sender, status.clone(), owner, &cancel);
                    }
                    Err(_) => break,
                }
                if permanent {
                    break;
                }
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(delay) => {}
                    Ok(()) = start_empty.changed() => {}
                }
            }
        }
    }
    close_attempt(&app, &router, &transport).await;
    if status.phase != Phase::Ready {
        let mut stopped: AccountRestoreStatus = status.clone().into();
        stopped.retrying = false;
        sender.send_replace(stopped);
    }
    {
        let mut slot = app
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if app.account_restore.owner.load(Ordering::Acquire) != owner {
            return;
        }
        if status.phase != Phase::Ready
            && let Ok(next) = app.store().update_account_restore(
                status.attempt_generation,
                status.phase,
                status.reason,
                status.retry_at_ms,
                false,
            )
        {
            let mut stopped: AccountRestoreStatus = next.into();
            stopped.retrying = false;
            sender.send_replace(stopped);
        }
        if app.account_restore.owner.load(Ordering::Acquire) == owner {
            slot.take();
            if status.phase == Phase::Ready {
                // #32: the words' root stays open for the backup search's foreground window
                // only, then goes (sooner on install, skip or lock).
                super::backup_search::release_root_after_window(&app);
            }
        }
    }
}

/// Publishes one guarded journal phase through the existing progress owner.
pub(super) fn set_phase(
    app: &crate::HubApp,
    owner: u64,
    cancel: &CancellationToken,
    sender: &watch::Sender<AccountRestoreStatus>,
    status: &mut hub_store::AccountRestoreJournalStatus,
    phase: Phase,
) -> Result<(), Reason> {
    *status = with_owned(app, owner, cancel, || {
        app.store()
            .update_account_restore(status.attempt_generation, phase, None, None, true)
    })?;
    publish(app, sender, status.clone(), owner, cancel);
    Ok(())
}

/// Ends an attempt's own listener and endpoint, when it left them open.
async fn close_attempt(
    app: &crate::HubApp,
    router: &Mutex<Option<hub_net::HubRouter>>,
    transport: &Mutex<Option<IrohEndpoint>>,
) {
    let active = router.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(active) = active {
        let _ = active.shutdown().await;
    }
    let endpoint = transport
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(endpoint) = endpoint {
        app.mailbox_resources.close_from(endpoint.id());
        endpoint.close().await;
    }
}

/// Runs synchronous activation writes under the existing owner fence.
pub(super) fn with_owned<R>(
    app: &crate::HubApp,
    owner: u64,
    cancel: &CancellationToken,
    action: impl FnOnce() -> hub_store::StoreResult<R>,
) -> Result<R, Reason> {
    let _slot = app
        .account_restore
        .cancel
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !owned(app, owner, cancel) {
        return Err(Reason::ActivationFailed);
    }
    action().map_err(|_| Reason::ActivationFailed)
}
