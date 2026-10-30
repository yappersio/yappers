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
pub(super) fn publish_bounded(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
    now_ms: u64,
) -> Result<impl Future<Output = bool> + use<>, LocalHubCardError> {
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
    Ok(async move {
        matches!(
            tokio::time::timeout(Duration::from_secs(3), publish).await,
            Ok(Ok(true))
        )
    })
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
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(error) => return Err(error),
            }
        }
    })
    .await
    .map_err(|_| LocalHubCardError::Publication(Box::new(FetchError::Deadline.into())))?
}
