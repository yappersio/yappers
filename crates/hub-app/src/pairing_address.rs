//! The route a pairing code names, shared by the joining and the inviting side.

use std::time::Duration;

use hub_net::EndpointMode;

use crate::pairing_joiner::{PAIRING_PUBLIC_RELAY_WAIT, PAIRING_RELAY_ONLY_WAIT};

/// How long a pairing start waits for its endpoint's home relay in `mode`; a local-only
/// endpoint uses no relay and is not waited for.
pub(crate) const fn pairing_relay_wait(mode: EndpointMode) -> Duration {
    match mode {
        EndpointMode::Public => PAIRING_PUBLIC_RELAY_WAIT,
        EndpointMode::RelayOnly => PAIRING_RELAY_ONLY_WAIT,
        EndpointMode::LocalOnly => Duration::ZERO,
    }
}

/// The address a pairing code names for `endpoint`, once it has a route the other device can
/// dial ([`hub_net::wait_until_reachable`], waiting at most `relay_wait` for its home relay):
/// its shareable address ([`hub_net::shareable_addr`]), so a privacy-mode code names its
/// relay alone, never an IP address.
pub(crate) async fn pairing_address(
    endpoint: &hub_net::IrohEndpoint,
    mode: EndpointMode,
    relay_wait: Duration,
    last_resort: &iroh::RelayMap,
) -> Result<hub_net::IrohEndpointAddr, crate::DevicePairingError> {
    hub_net::wait_until_reachable_or_last_resort(endpoint, mode, relay_wait, last_resort)
        .await
        .map_err(|_| crate::DevicePairingError::NetworkNotReady)?;
    Ok(hub_net::shareable_addr(endpoint))
}
