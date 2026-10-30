//! Test factory injection keeps actual trust installation but starts no relay client.

use super::*;
use std::future::Future;

tokio::task_local! { static OFFLINE: (); }

pub(super) fn active() -> bool {
    OFFLINE.try_with(|_| ()).is_ok()
}
pub(super) async fn scope<F: Future>(future: F) -> F::Output {
    OFFLINE.scope((), future).await
}

pub(super) async fn bind(mut config: EndpointConfig) -> Result<Endpoint, BindError> {
    let trusted = trusted_relay_map(config.mode, &config.relay_mode());
    let policy = crate::relays::trusted::install(config.endpoint_id(), trusted, &config.relays);
    config.mode = EndpointMode::LocalOnly;
    let endpoint = config
        .bind_with_discovery(DiscoveryMode::Unpublished)
        .await?;
    policy.hold_until_closed(&endpoint);
    Ok(endpoint)
}
