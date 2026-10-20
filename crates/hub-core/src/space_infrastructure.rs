//! Space-owned relay preferences; mailbox pinning is deferred until after v1.
use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalShapeError, OpaqueExtensions, canonical_body},
    limits::{RELAY_URL_BYTES, SMALL_EXTENSION_BYTES},
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

pub const SPACE_RELAY_URLS: usize = 3;
pub type SpaceRelayUrls = BoundedVec<BoundedString<RELAY_URL_BYTES>, SPACE_RELAY_URLS>;
const BODY_BYTES: usize = 2 + SPACE_RELAY_URLS * (2 + RELAY_URL_BYTES) + SMALL_EXTENSION_BYTES;

/// Empty relays clears the pin. Text stays exactly as authored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceInfrastructureSetAction {
    pub version: WireVersion,
    pub relays: SpaceRelayUrls,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceInfrastructureSetAction {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let mut seen = Vec::new();
        for relay in self.relays.as_slice() {
            let parsed = space_relay_url(relay.as_str())?;
            if seen.contains(&parsed) {
                return Err(CanonicalShapeError::new("duplicate Space relay"));
            }
            seen.push(parsed);
        }
        Ok(())
    }
}

/// Shared admission/use rule for an automatically selected Space relay.
pub fn space_relay_url(text: &str) -> Result<url::Url, CanonicalShapeError> {
    let invalid = || CanonicalShapeError::new("invalid Space relay URL");
    if text.len() > RELAY_URL_BYTES
        || text.contains('@')
        || text.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(invalid());
    }
    let parsed = url::Url::parse(text).map_err(|_| invalid())?;
    let public_v4 = |ip: std::net::Ipv4Addr| {
        !ip.is_loopback()
            && !ip.is_private()
            && !ip.is_link_local()
            && !ip.is_unspecified()
            && !ip.is_multicast()
            && !ip.is_broadcast()
    };
    let host_allowed = match parsed.host() {
        Some(url::Host::Domain(host)) => {
            let host = host.trim_end_matches('.');
            host != "localhost" && !host.ends_with(".localhost")
        }
        Some(url::Host::Ipv4(ip)) => public_v4(ip),
        Some(url::Host::Ipv6(ip)) => ip.to_ipv4_mapped().map_or_else(
            || {
                !ip.is_loopback()
                    && !ip.is_unique_local()
                    && !ip.is_unicast_link_local()
                    && !ip.is_unspecified()
                    && !ip.is_multicast()
            },
            public_v4,
        ),
        None => false,
    };
    if parsed.scheme() != "https"
        || !host_allowed
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path() != "/"
        || parsed.as_str().len() > RELAY_URL_BYTES
    {
        return Err(invalid());
    }
    Ok(parsed)
}

canonical_body!(RoomSpaceInfrastructureSetAction, "space-infrastructure-set-v1",
    BODY_BYTES, RoomSpaceInfrastructureSetAction::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
