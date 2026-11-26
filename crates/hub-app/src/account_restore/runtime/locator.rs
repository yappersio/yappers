//! Existing root-signed locator publication through the retained friend registry.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;

/// Publishes the restore locator of `status`'s restore at `endpoint` under `nonce`, sealed at
/// seal `generation`; with none, at the generation the record under the locator key names (the
/// owner's parked record, or this restore's own earlier locator), else 0. Returns the time its
/// lifetime ends when a relay took it, and the generation it was sealed at.
#[allow(
    clippy::too_many_arguments,
    reason = "existing signed locator scope and transport policy stay explicit"
)]
pub(in crate::account_restore) async fn publish_locator(
    registry: &dyn hub_net::short_code_registry::ShortCodeRegistry,
    secrets: &hub_crypto::RestoreRendezvousSecrets,
    endpoint: &IrohEndpoint,
    (account_id, claimant_endpoint_id): (hub_core::ids::AccountId, IrohEndpointId),
    nonce: [u8; 32],
    lifetime_ms: u64,
    generation: Option<u32>,
) -> Option<(tokio::time::Instant, u32)> {
    let generation = match generation {
        Some(generation) => generation,
        None => current_generation(registry, secrets).await,
    };
    let routes = crate::account_restore::friends::route_hints(endpoint);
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
    let packet = secrets
        .sign_locator_packet(&locator, generation, &mut OsEntropy)
        .ok()?;
    registry.publish_packet(&packet).await.ok()?;
    Some((
        tokio::time::Instant::now() + Duration::from_millis(lifetime_ms),
        generation,
    ))
}

/// The seal generation the record under `secrets`' locator key names; 0 when none reads. The
/// record is signed by the words' locator key, so only the account (or a friend republishing
/// its signed record) put it there.
async fn current_generation(
    registry: &dyn hub_net::short_code_registry::ShortCodeRegistry,
    secrets: &hub_crypto::RestoreRendezvousSecrets,
) -> u32 {
    let key = secrets.locator_key();
    let Ok(Some(packet)) = registry.resolve_packet(&key).await else {
        return 0;
    };
    hub_net::short_code_registry::restore_locator_record(&packet, &key)
        .ok()
        .and_then(|record| hub_crypto::restore_record_kind(&record.sealed))
        .map_or(0, hub_crypto::RestoreRecordKind::generation)
}
