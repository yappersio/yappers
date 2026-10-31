//! Existing friend mutations wait briefly for current authority publication while live work continues.
//! The shared publisher retains its original account admission and finite network deadline.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use crate::{HubApp, LocalHubCardError};
use hub_crypto::DeviceKeyBundle;
use hub_net::IrohEndpoint;
use hub_store::LocalIdentity;
use std::{sync::Arc, time::Duration};

/// Prepares the current route and starts its finite publication; the caller waits at most three seconds.
pub(super) async fn publish_bounded(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
    now_ms: u64,
) -> Result<bool, LocalHubCardError> {
    Box::pin(prepare_initial(app, identity, endpoint, device)).await?;
    let card = app.prepare_local_hub_card_for_active_device(identity, endpoint, device, now_ms)?;
    let (app, endpoint, device) = (Arc::clone(app), endpoint.clone(), Arc::clone(device));
    let publish = tokio::spawn(async move {
        let published = app
            .publish_local_hub_card_for_active_device(identity, &endpoint, &device, &card, now_ms)
            .await;
        if let Err(error) = &published {
            tracing::warn!(%error, "friend operation: the card was not published to the mailbox");
        }
        published.is_ok()
    });
    Ok(matches!(
        tokio::time::timeout(Duration::from_secs(3), publish).await,
        Ok(Ok(true))
    ))
}

/// A failed startup signup retains its creation intent; an attended action can resume it.
async fn prepare_initial(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    device: &DeviceKeyBundle,
) -> Result<(), LocalHubCardError> {
    use crate::mailbox::{authority::current::AuthorityPublishError, fetch::MAX_FETCH_TIME};
    let account = identity.account_id();
    if app
        .store()
        .mailbox()
        .current_control_image(account)
        .map_err(mailbox_error)?
        .is_some()
    {
        return Ok(());
    }
    if app
        .mailbox_catalog()
        .map_err(mailbox_error)?
        .stores()
        .next()
        .is_none()
        || app
            .store()
            .mailbox()
            .initial_setup(account)
            .map_err(mailbox_error)?
            .is_none_or(|intent| intent.completed)
    {
        return Err(LocalHubCardError::Publication(Box::new(
            AuthorityPublishError::Pending,
        )));
    }
    tokio::time::timeout(MAX_FETCH_TIME, async {
        loop {
            if let Err(error) =
                crate::mailbox::enrollment::resume_foreground(app, endpoint, account, device).await
            {
                tracing::debug!(%error, "friend operation: initial mailbox setup remains pending");
            }
            if app
                .store()
                .mailbox()
                .current_control_image(account)
                .map_err(mailbox_error)?
                .is_some()
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
    .await
    .map_err(|_| LocalHubCardError::Publication(Box::new(AuthorityPublishError::Pending)))?
}

/// Confirms shareable authority within one deadline, waiting only for an occupied account lane.
pub(super) async fn confirm_current(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
    now_ms: u64,
) -> Result<(), LocalHubCardError> {
    use crate::mailbox::{
        authority::current::AuthorityPublishError,
        fetch::{FetchError, MAX_FETCH_TIME},
    };
    tokio::time::timeout(MAX_FETCH_TIME, async {
        Box::pin(prepare_initial(app, identity, endpoint, device)).await?;
        loop {
            let card =
                app.prepare_local_hub_card_for_active_device(identity, endpoint, device, now_ms)?;
            match app
                .publish_prepared_authority(identity, endpoint, device, &card, now_ms)
                .await
            {
                Ok(report) if report.authority_changed => {
                    app.signal_mailbox_work(identity.account_id());
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                // Discovery needs a confirmed authority source; recovery continues independently.
                Ok(report) if report.published > 0 => return Ok(()),
                Ok(_) => {
                    return Err(LocalHubCardError::Publication(Box::new(
                        AuthorityPublishError::Pending,
                    )));
                }
                Err(LocalHubCardError::Publication(error))
                    if matches!(error.as_ref(), AuthorityPublishError::Fetch(error)
                        if matches!(error.as_ref(), FetchError::Busy)) =>
                {
                    let resources = app
                        .mailbox_resources
                        .get(identity.account_id())
                        .map_err(|error| LocalHubCardError::Publication(Box::new(error.into())))?;
                    let permit = resources.setup.acquire().await.map_err(|_| {
                        mailbox_error(hub_store::mailbox::MailboxError::StateChanged)
                    })?;
                    drop(permit);
                }
                Err(error) => return Err(error),
            }
        }
    })
    .await
    .map_err(|_| LocalHubCardError::Publication(Box::new(FetchError::Deadline.into())))?
}

fn mailbox_error(error: hub_store::mailbox::MailboxError) -> LocalHubCardError {
    LocalHubCardError::Publication(Box::new(error.into()))
}
#[cfg(all(test, windows))]
mod tests;
