//! Due and startup replay of sealed sibling entries below this build's format. Stored
//! provenance is a scope to corroborate, never a retained authority grant.
use super::{DmHistoryError, admission, authorization};
use crate::{HubApp, StateInvalidationScope};
use hub_core::codec::CanonicalWireError;
use hub_crypto::{DeviceKeyBundle, local_history::SealedLocalHistory};
use hub_store::LocalIdentity;
use std::sync::Arc;

pub(super) async fn run_owned(
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    cancel: tokio_util::sync::CancellationToken,
) {
    let mut events = app.subscribe_state_invalidations();
    loop {
        let due = match replay_controlled(
            &app,
            identity,
            &device,
            cancel.clone(),
            #[cfg(test)]
            None,
            #[cfg(test)]
            None,
        )
        .await
        {
            Ok(due) => due,
            Err(DmHistoryError::Cancelled) => return,
            Err(error) => {
                tracing::debug!(?error, "parked history replay retained its original");
                None
            }
        };
        let deadline = async {
            match due {
                Some(at) => {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        at.saturating_sub(hub_core::time::unix_now_ms_saturating()),
                    ))
                    .await
                }
                None => std::future::pending().await,
            }
        };
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = &mut deadline => break,
                event = events.recv() => match event {
                    Ok(event) if event.account_id == identity.account_id()
                        && event.scopes.as_slice().contains(&StateInvalidationScope::DmHistory) => break,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    _ => {}
                }
            }
        }
    }
}
#[cfg(test)]
pub(super) async fn replay_parked_history(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
) -> Result<(), DmHistoryError> {
    replay_with_cancel(
        app,
        identity,
        device,
        tokio_util::sync::CancellationToken::new(),
        #[cfg(test)]
        None,
    )
    .await
}
#[cfg(test)]
pub(super) async fn replay_with_cancel(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    cancel: tokio_util::sync::CancellationToken,
    #[cfg(test)] ready: Option<Arc<tokio::sync::Notify>>,
) -> Result<(), DmHistoryError> {
    replay_controlled(
        app,
        identity,
        device,
        cancel,
        #[cfg(test)]
        ready,
        #[cfg(test)]
        None,
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
pub(super) async fn replay_with_after_apply_hook(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    after_apply: Arc<dyn Fn(&HubApp) + Send + Sync>,
) -> Result<(), DmHistoryError> {
    replay_controlled(
        app,
        identity,
        device,
        tokio_util::sync::CancellationToken::new(),
        None,
        Some(after_apply),
    )
    .await
    .map(|_| ())
}
async fn replay_controlled(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    cancel: tokio_util::sync::CancellationToken,
    #[cfg(test)] ready: Option<Arc<tokio::sync::Notify>>,
    #[cfg(test)] after_apply: Option<AfterApplyHook>,
) -> Result<Option<u64>, DmHistoryError> {
    let mut after = None;
    let mut due: Option<u64> = None;
    loop {
        if cancel.is_cancelled() {
            return Err(DmHistoryError::Cancelled);
        }
        let app = Arc::clone(app);
        let device = Arc::clone(device);
        let stopped = cancel.clone();
        let runtime = tokio::runtime::Handle::current();
        #[cfg(test)]
        let ready = ready.clone();
        #[cfg(test)]
        let after_apply = after_apply.clone();
        // One bounded job owns its strong references. Await it unconditionally;
        // shutdown cancels new actions and joins, never aborts a writer.
        let job = tokio::task::spawn_blocking(move || {
            runtime.block_on(replay_page(
                &app,
                identity,
                &device,
                after,
                &stopped,
                #[cfg(test)]
                ready,
                #[cfg(test)]
                after_apply,
            ))
        });
        let (next, more, page_due) = job.await.map_err(|_| DmHistoryError::Writer)??;
        if let Some(at) = page_due {
            due = Some(due.map_or(at, |old| old.min(at)));
        }
        after = next;
        if !more {
            return Ok(due);
        }
        tokio::task::yield_now().await;
    }
}
async fn replay_page(
    app: &HubApp,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    after: Option<hub_store::ParkedHistoryCursor>,
    cancel: &tokio_util::sync::CancellationToken,
    #[cfg(test)] ready: Option<Arc<tokio::sync::Notify>>,
    #[cfg(test)] after_apply: Option<AfterApplyHook>,
) -> Result<(Option<hub_store::ParkedHistoryCursor>, bool, Option<u64>), DmHistoryError> {
    if cancel.is_cancelled() {
        return Err(DmHistoryError::Cancelled);
    }
    authorization::validate_local(app, identity, device)?;
    let page = app
        .store()
        .parked_history_page(hub_core::FORMAT_LEVEL, after.as_ref())?;
    let mut due: Option<u64> = None;
    for row in page.rows {
        if cancel.is_cancelled() {
            return Err(DmHistoryError::Cancelled);
        }
        // A row cannot turn a current local-key failure into a skipped source.
        authorization::validate_local(app, identity, device)?;
        let sealed = match SealedLocalHistory::decode(&row.bytes) {
            Ok(sealed) => sealed,
            Err(_) => {
                retained_row(app, identity, device, "sealed-codec")?;
                continue;
            }
        };
        let scope = sealed.scope();
        if scope.account != identity.account_id()
            || scope.local_device != identity.device_id()
            || scope.local_generation != identity.device_generation()
        {
            return Err(DmHistoryError::Identity);
        }
        if scope.peer != row.key.peer || sealed.item() != &row.key.item {
            retained_row(app, identity, device, "row-binding")?;
            continue;
        }
        // Provenance refusal is row-local. Keep its bytes and format, then
        // continue the bounded raw page to other independently authorized rows.
        let Some(context) = current_source(
            app,
            identity,
            device,
            authorization::authorize(
                app,
                identity,
                device,
                scope.sibling_endpoint,
                Some((scope.sibling_device, scope.sibling_generation)),
            ),
        )?
        else {
            continue;
        };
        let entry = match sealed.open(device) {
            Ok(entry) => entry,
            Err(_) => {
                retained_row(app, identity, device, "sealed-entry")?;
                continue;
            }
        };
        match entry.decode() {
            Err(CanonicalWireError::Unknown(_)) => {
                if current_source(
                    app,
                    identity,
                    device,
                    authorization::revalidate(app, identity, device, &context),
                )?
                .is_none()
                {
                    continue;
                }
                if cancel.is_cancelled() {
                    return Err(DmHistoryError::Cancelled);
                }
                let Some(frontier) = current_source(
                    app,
                    identity,
                    device,
                    app.validated_sync_frontier(&context)
                        .map_err(DmHistoryError::from),
                )?
                else {
                    continue;
                };
                let settled = app.store().settle_parked_history(
                    &row,
                    false,
                    hub_core::FORMAT_LEVEL,
                    &identity,
                    &frontier,
                );
                if matches!(
                    settled,
                    Err(hub_store::MessageArchiveStoreError::PreparedStateChanged)
                ) {
                    retained_row(app, identity, device, "settlement-changed")?;
                    continue;
                }
                settled?;
            }
            Err(_) => {
                retained_row(app, identity, device, "canonical-entry")?;
                continue;
            }
            Ok(_) => {
                if current_source(
                    app,
                    identity,
                    device,
                    authorization::revalidate(app, identity, device, &context),
                )?
                .is_none()
                {
                    continue;
                }
                // The existing session budget and cancellation bound async
                // delivery-lock waits. A synchronous admitted writer finishes
                // before this select can run again; it is never aborted midway.
                let admission = admission::apply_entry(
                    app,
                    identity,
                    device,
                    admission::CopySource::Session(&context),
                    &entry,
                );
                #[cfg(test)]
                let admission = {
                    let mut future = Box::pin(admission);
                    let ready = ready.clone();
                    std::future::poll_fn(move |cx| {
                        let polled = std::future::Future::poll(future.as_mut(), cx);
                        // Signal only after the normal handler actually yielded.
                        // With the real delivery guard held this is its lock wait.
                        if polled.is_pending()
                            && let Some(ready) = &ready
                        {
                            ready.notify_one();
                        }
                        polled
                    })
                };
                let changed = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(DmHistoryError::Cancelled),
                    result = tokio::time::timeout(super::DmHistorySessionConfig::production().session_timeout,
                        admission) =>
                        result.map_err(|_| DmHistoryError::Timeout)?,
                };
                // An entry this build still refuses stays parked (code review app-sync-dm #3).
                let changed = match changed {
                    Err(error) if error.refuses_entry() => {
                        if let DmHistoryError::Store(
                            hub_store::MessageArchiveStoreError::EditNotDue { due_at_ms },
                        ) = &error
                        {
                            due = Some(due.map_or(*due_at_ms, |old| old.min(*due_at_ms)));
                        }
                        retained_row(app, identity, device, "refused-entry")?;
                        continue;
                    }
                    changed => changed?,
                };
                if changed {
                    app.notify_dm_history_changed(identity.account_id());
                    let _ = app.publish_state_invalidation(
                        identity.account_id(),
                        [
                            StateInvalidationScope::Conversation {
                                peer_account_id: entry.peer,
                            },
                            StateInvalidationScope::Activity,
                        ],
                    );
                }
                #[cfg(test)]
                if let Some(after_apply) = &after_apply {
                    after_apply(app);
                }
                if current_source(
                    app,
                    identity,
                    device,
                    authorization::revalidate(app, identity, device, &context),
                )?
                .is_none()
                {
                    continue;
                }
                if cancel.is_cancelled() {
                    return Err(DmHistoryError::Cancelled);
                }
                let Some(frontier) = current_source(
                    app,
                    identity,
                    device,
                    app.validated_sync_frontier(&context)
                        .map_err(DmHistoryError::from),
                )?
                else {
                    continue;
                };
                let settled = app.store().settle_parked_history(
                    &row,
                    true,
                    hub_core::FORMAT_LEVEL,
                    &identity,
                    &frontier,
                );
                if matches!(
                    settled,
                    Err(hub_store::MessageArchiveStoreError::PreparedStateChanged)
                ) {
                    retained_row(app, identity, device, "settlement-changed")?;
                    continue;
                }
                settled?;
            }
        }
    }
    Ok((page.next, page.more, due))
}

/// Only explicit source refusal is isolated. Database, entropy and admission
/// errors still stop the traversal; no failed row gets a format settlement.
fn current_source<T>(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    result: Result<T, DmHistoryError>,
) -> Result<Option<T>, DmHistoryError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(
            DmHistoryError::Identity
            | DmHistoryError::Authority(crate::SyncAuthorityStateError::Authorization(_)),
        ) => {
            retained_row(app, identity, device, "source-refused")?;
            Ok(None)
        }
        Err(error) => Err(error),
    }
}
fn retained_row(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    reason: &'static str,
) -> Result<(), DmHistoryError> {
    authorization::validate_local(app, identity, device)?;
    tracing::debug!(
        reason,
        "parked history row retained; continuing bounded page"
    );
    Ok(())
}

#[cfg(test)]
type AfterApplyHook = Arc<dyn Fn(&HubApp) + Send + Sync>;
