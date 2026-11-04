//! Durable friend mutations wake publication; explicit discovery can await current confirmation.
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

/// Wakes the existing owners; only retained verified discovery counts as published.
pub(super) fn schedule(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
) -> bool {
    app.signal_mailbox_work(identity.account_id());
    app.notify_account_state_changed(identity.account_id());
    app.current_friend_invite(device, "").is_ok()
}

/// Already certified paired devices do not need to initialize the root's mailbox.
pub(super) async fn prepare_request(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
) -> Result<(), LocalHubCardError> {
    if app
        .store()
        .mailbox()
        .preferred_device_certificate(identity.account_id(), device.device_id())
        .map_err(mailbox_error)?
        .is_some()
    {
        return Ok(());
    }
    prepare_initial(app, identity, endpoint, device).await
}

/// A failed startup signup retains its creation intent; an attended action can resume it.
async fn prepare_initial(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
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
            let repo = app.store().mailbox();
            if repo
                .confirmed_authority_locator(
                    identity.account_id(),
                    card.card().unsigned.manifest_id,
                )
                .is_ok()
                && repo
                    .discovery_publication_confirmed(identity.account_id())
                    .map_err(mailbox_error)?
            {
                return Ok(());
            }
            match app
                .publish_prepared_authority(identity, endpoint, device, &card, now_ms)
                .await
            {
                Ok(report) if report.authority_changed => {
                    app.signal_mailbox_work(identity.account_id());
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Ok(_) => {
                    if app
                        .store()
                        .mailbox()
                        .discovery_publication_confirmed(identity.account_id())
                        .map_err(mailbox_error)?
                    {
                        return Ok(());
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Err(LocalHubCardError::Publication(error))
                    if matches!(error.as_ref(), AuthorityPublishError::Pending) =>
                {
                    tokio::time::sleep(Duration::from_secs(1)).await;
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
