//! Existing root-signed locator publication through the retained friend registry.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;

/// Publishes the restore locator of `status`'s restore at `endpoint` under `nonce`; the time
/// its lifetime ends when a relay took it.
#[allow(
    clippy::too_many_arguments,
    reason = "existing signed locator scope and transport policy stay explicit"
)]
pub(in crate::account_restore) async fn publish_locator(
    registry: &dyn hub_net::short_code_registry::ShortCodeRegistry,
    secrets: &hub_crypto::RestoreRendezvousSecrets,
    endpoint: &IrohEndpoint,
    mode: EndpointMode,
    (account_id, claimant_endpoint_id): (hub_core::ids::AccountId, IrohEndpointId),
    nonce: [u8; 32],
    lifetime_ms: u64,
) -> Option<tokio::time::Instant> {
    let routes = crate::account_restore::friends::route_hints(endpoint, mode);
    let issued_at_ms = unix_now_ms_saturating();
    let locator = hub_core::restore_locator::RestoreLocatorBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        claimant_endpoint_id,
        nonce,
        issued_at_ms,
        expires_at_ms: issued_at_ms.saturating_add(lifetime_ms),
        direct_addresses: routes.0,
        relay_urls: routes.1,
    };
    let packet = secrets.sign_locator_packet(&locator, &mut OsEntropy).ok()?;
    registry.publish_packet(&packet).await.ok()?;
    Some(tokio::time::Instant::now() + Duration::from_millis(lifetime_ms))
}
