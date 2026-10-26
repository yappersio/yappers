//! Publication-free endpoints share the central transport and trusted-relay lifecycle.
#![deny(missing_docs)]
#![cfg_attr(clippy, deny(warnings))]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::{AddressLookupConfig, EndpointConfig, EndpointMode};
use iroh::{
    Endpoint, RelayMap, RelayMode,
    endpoint::{BindError, Builder, PortmapperConfig},
};

/// Whether a bound endpoint installs address publication and lookup components.
pub(super) enum DiscoveryMode {
    /// Normal account endpoint, using its configured discovery components.
    Published,
    /// Daily writer or probe, with no discovery publication, lookup or port mapping.
    Unpublished,
}
impl DiscoveryMode {
    /// Keeps all discovery components out of writer/probe endpoints.
    pub(super) fn apply_lookup(self, lookup: AddressLookupConfig, builder: Builder) -> Builder {
        match self {
            Self::Published => lookup.apply(builder),
            Self::Unpublished => builder.portmapper_config(PortmapperConfig::Disabled),
        }
    }
}

impl EndpointConfig {
    /// Binds a writer or probe without publishing an address or starting lookup services.
    /// Transport choice, resource limits and trusted-relay installation remain shared
    /// with the normal factory. Callers must supply a configured or verified route.
    pub async fn bind_unpublished(self) -> Result<Endpoint, BindError> {
        self.bind_with_discovery(DiscoveryMode::Unpublished).await
    }
}

/// Installs a deny-by-default policy even when a private endpoint has no home relays.
pub(super) fn trusted_relay_map(
    mode: EndpointMode,
    relays: &Option<RelayMode>,
) -> Option<RelayMap> {
    if mode != EndpointMode::RelayOnly {
        return None;
    }
    Some(match relays {
        Some(RelayMode::Custom(map)) => map.clone(),
        _ => RelayMap::empty(),
    })
}

#[cfg(test)]
mod tests;
