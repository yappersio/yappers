//! Startup replay of sealed sibling entries below this build's format. Stored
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
    if let Err(error) = replay_with_cancel(
        &app,
        identity,
        &device,
        cancel,
        #[cfg(test)]
        None,
    )
    .await
    {
        tracing::debug!(
            ?error,
            "parked history replay: original retained for a later startup"
        );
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
pub(super) async fn replay_with_cancel(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    cancel: tokio_util::sync::CancellationToken,
    #[cfg(test)] ready: Option<Arc<tokio::sync::Notify>>,
) -> Result<(), DmHistoryError> {
    let mut after = None;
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
            ))
        });
        let (next, more) = job.await.map_err(|_| DmHistoryError::Writer)??;
        after = next;
        if !more {
            return Ok(());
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
) -> Result<(Option<hub_store::ParkedHistoryCursor>, bool), DmHistoryError> {
    if cancel.is_cancelled() {
        return Err(DmHistoryError::Cancelled);
    }
    authorization::validate_local(app, identity, device)?;
    let page = app
        .store()
        .parked_history_page(hub_core::FORMAT_LEVEL, after.as_ref())?;
    for row in page.rows {
        if cancel.is_cancelled() {
            return Err(DmHistoryError::Cancelled);
        }
        let sealed = SealedLocalHistory::decode(&row.bytes)
            .map_err(hub_store::MessageArchiveStoreError::from)?;
        let scope = sealed.scope();
        if scope.account != identity.account_id()
            || scope.peer != row.key.peer
            || sealed.item() != &row.key.item
        {
            return Err(DmHistoryError::InvalidPage);
        }
        // A revoked/replaced sibling or changed local key leaves the original
        // and its prior format intact; a later successful startup can retry.
        let context = authorization::authorize(
            app,
            identity,
            device,
            scope.sibling_endpoint,
            Some((scope.sibling_device, scope.sibling_generation)),
        )?;
        let entry = sealed
            .open(device)
            .map_err(hub_store::MessageArchiveStoreError::from)?;
        match entry.decode() {
            Err(CanonicalWireError::Unknown(_)) => {
                authorization::revalidate(app, identity, device, &context)?;
                if cancel.is_cancelled() {
                    return Err(DmHistoryError::Cancelled);
                }
                app.store().settle_parked_history(
                    &row,
                    false,
                    hub_core::FORMAT_LEVEL,
                    &identity,
                    &app.validated_sync_frontier(&context)?,
                )?;
            }
            Err(error) => return Err(error.into()),
            Ok(_) => {
                authorization::revalidate(app, identity, device, &context)?;
                // The existing session budget and cancellation bound async
                // delivery-lock waits. A synchronous admitted writer finishes
                // before this select can run again; it is never aborted midway.
                let admission = admission::apply(app, identity, device, &context, &entry, None);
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
                        result.map_err(|_| DmHistoryError::Timeout)??,
                };
                authorization::revalidate(app, identity, device, &context)?;
                if cancel.is_cancelled() {
                    return Err(DmHistoryError::Cancelled);
                }
                app.store().settle_parked_history(
                    &row,
                    true,
                    hub_core::FORMAT_LEVEL,
                    &identity,
                    &app.validated_sync_frontier(&context)?,
                )?;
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
            }
        }
    }
    Ok((page.next, page.more))
}
