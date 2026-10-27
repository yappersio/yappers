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
    let choice = config.relays.clone();
    config.mode = EndpointMode::LocalOnly;
    let endpoint = config
        .bind_with_discovery(DiscoveryMode::Unpublished)
        .await?;
    if let Some(map) = trusted {
        let id = endpoint.id();
        let generation = crate::relays::trusted::install(id, map, &choice);
        let closed = endpoint.closed();
        tokio::spawn(async move {
            closed.await;
            crate::relays::trusted::forget_bind(id, generation);
        });
    }
    Ok(endpoint)
}
