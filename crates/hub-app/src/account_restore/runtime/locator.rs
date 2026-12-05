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
/// the generation the record under the locator key names (the owner's parked record, or this
/// restore's own earlier locator; 0 when no relay holds one), or at the one `choose` picks from
/// it (the search after Ready: [`crate::account_restore::backup_search::search_seal_generation`]).
/// RT-2: a
/// read that fails publishes nothing (the caller tries again later), so a relay error or a
/// timeout never seals at a generation every older grant opens. `gate`, the restore's own
/// hint admission, is set to the generation before the locator goes out. Returns the time its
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
    choose: Option<&(dyn Fn(u32) -> u32 + Sync)>,
    gate: Option<&std::sync::atomic::AtomicU32>,
) -> Option<(tokio::time::Instant, u32)> {
    let read = current_generation(registry, secrets).await?;
    let generation = choose.map_or(read, |choose| choose(read));
    if let Some(gate) = gate {
        gate.store(generation, std::sync::atomic::Ordering::SeqCst);
    }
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

/// The seal generation the record under `secrets`' locator key names; 0 when every relay
/// answered that it holds none. The record is signed by the words' locator key, so only the
/// account (or a friend republishing its signed record) put it there. RT-2: `None` when the
/// read failed or the record does not decode -- never 0.
async fn current_generation(
    registry: &dyn hub_net::short_code_registry::ShortCodeRegistry,
    secrets: &hub_crypto::RestoreRendezvousSecrets,
) -> Option<u32> {
    let key = secrets.locator_key();
    let Some(packet) = registry.resolve_packet(&key).await.ok()? else {
        return Some(0);
    };
    hub_net::short_code_registry::restore_locator_record(&packet, &key)
        .ok()
        .and_then(|record| hub_crypto::restore_record_kind(&record.sealed))
        .map(hub_crypto::RestoreRecordKind::generation)
}
