//! ADR 0055 plan slice S17b: a device's dialable address as a scoped Space
//! link carries it -- the endpoint id plus the direct addresses and relay
//! URLs it can be reached at. A scoped invite ticket
//! ([`super::ScopedInviteTicket`]) and a scoped join link
//! ([`crate::ScopedJoinLink`]) both carry one for their issuing device.
//!
//! A bare endpoint id is dialable only where discovery resolves ids (the
//! desktop's `EndpointMode::Public`, through iroh's public DNS discovery);
//! `EndpointMode::LocalOnly`, or any network without that discovery,
//! resolves nothing, so a link naming only an id can never be redeemed
//! there -- exactly what a native smoke found on two local-only desktops.
//! This hint therefore carries the relay URLs a link's issuer can be reached
//! through, in the same bounded, strictly sorted and unique
//! [`DirectAddresses`]/[`RelayUrls`] a friend invite's HubCard already
//! carries, and always at least one of them: a hint with nothing to dial is
//! refused when it is built ([`ScopedEndpointHintError::NoAddress`]), so no
//! link is ever created without one.
//!
//! A hint handed to strangers carries **no IP address** (PRIV-2): when the
//! endpoint has a relay URL, [`ScopedEndpointHint::from_endpoint_addr`]
//! keeps the relay and drops every direct address, public and LAN alike, so
//! a link posted in public never shows its creator's home or office
//! address. A direct address survives only on a local-only endpoint, where
//! there is no relay to carry the first packets. After the relayed
//! handshake, iroh exchanges direct path candidates with a friend or member
//! as usual.
//!
//! The binary form both links embed is [`LinkEndpointHint`]'s; this module
//! builds one from an endpoint and proves it dialable.

use hub_core::{
    bounded::BoundedString,
    ids::IrohEndpointId,
    manifest::{DirectAddresses, RelayUrls},
    scoped_link::{LinkEndpointHint, ScopedEndpointHintError},
};
use hub_net::{EndpointHintError, IrohEndpointAddr, endpoint_addr_from_hints};

/// A scoped Space device's dialable address (see this module's doc). Built
/// only through [`Self::from_endpoint_addr`] or decoded from a link, so
/// every value carries at least one direct address or relay URL, both lists
/// strictly sorted and unique, and every part parses as a dialable address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedEndpointHint(LinkEndpointHint);

impl ScopedEndpointHint {
    /// The hint a device shares of its own `endpoint` in a link, a ticket or
    /// a hint for a non-member: [`Self::from_endpoint_addr`] of its shareable
    /// address ([`hub_net::shareable_addr`]), so in privacy mode it names the
    /// relay alone and is [`ScopedEndpointHintError::NoAddress`] without one,
    /// never a LAN address.
    pub fn of_local_endpoint(
        endpoint: &hub_net::IrohEndpoint,
    ) -> Result<Self, ScopedEndpointHintError> {
        Self::from_endpoint_addr(&hub_net::shareable_addr(endpoint))
    }

    /// Builds the hint for a live endpoint's own address -- the local
    /// endpoint's, when a device shares a link
    /// (`crate::AccountNetworkRuntime::scoped_endpoint_hint`): its relay URLs
    /// as text, sorted and deduplicated, and **no direct address** whenever
    /// it has a relay (see this module's doc, PRIV-2). A local-only endpoint,
    /// which has no relay, keeps its direct addresses so its link still
    /// dials. Refused with [`ScopedEndpointHintError::NoAddress`] when the
    /// address has neither (a peer could only dial the bare id), and with
    /// [`ScopedEndpointHintError::Limit`] when it has more, or longer,
    /// entries than [`DirectAddresses`]/[`RelayUrls`] hold -- never silently
    /// truncated, the same way the signed device route every friend invite
    /// carries refuses one (`local_device`'s own `bounded_addresses`).
    pub fn from_endpoint_addr(address: &IrohEndpointAddr) -> Result<Self, ScopedEndpointHintError> {
        let mut relays = address
            .relay_urls()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        relays.sort_unstable();
        relays.dedup();
        let mut direct = if relays.is_empty() {
            address
                .ip_addrs()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        direct.sort_unstable();
        direct.dedup();
        let direct_addresses = DirectAddresses::new(
            direct
                .into_iter()
                .map(BoundedString::new)
                .collect::<Result<Vec<_>, _>>()?,
        )?;
        let relay_urls = RelayUrls::new(
            relays
                .into_iter()
                .map(BoundedString::new)
                .collect::<Result<Vec<_>, _>>()?,
        )?;
        Self::from_wire(LinkEndpointHint::new(
            IrohEndpointId::from_bytes(*address.id.as_bytes()),
            direct_addresses,
            relay_urls,
        )?)
    }

    /// `hint` as a link carried it, refused with
    /// [`ScopedEndpointHintError::Undialable`] when its id is not a valid key.
    pub(crate) fn from_wire(hint: LinkEndpointHint) -> Result<Self, ScopedEndpointHintError> {
        let hint = Self(hint);
        hint.endpoint_addr()
            .map_err(|_| ScopedEndpointHintError::Undialable)?;
        Ok(hint)
    }

    /// The hint as a link carries it.
    pub(crate) const fn wire(&self) -> &LinkEndpointHint {
        &self.0
    }

    #[must_use]
    pub const fn iroh_endpoint_id(&self) -> IrohEndpointId {
        self.0.iroh_endpoint_id()
    }

    #[must_use]
    pub const fn direct_addresses(&self) -> &DirectAddresses {
        self.0.direct_addresses()
    }

    #[must_use]
    pub const fn relay_urls(&self) -> &RelayUrls {
        self.0.relay_urls()
    }

    /// The full address a redemption dials: the endpoint id plus every
    /// direct address and relay URL this hint carries, never the bare id
    /// alone (`session_runtime`'s own invite and join-link redemptions).
    pub fn endpoint_addr(&self) -> Result<IrohEndpointAddr, EndpointHintError> {
        endpoint_addr_from_hints(
            self.0.iroh_endpoint_id(),
            self.0.direct_addresses(),
            self.0.relay_urls(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, SocketAddr};

    use hub_core::{bounded::LimitError, limits::ENDPOINT_DIRECT_ADDRESSES};
    use iroh::SecretKey;

    use super::*;

    fn endpoint_id(seed: u8) -> iroh::EndpointId {
        SecretKey::from_bytes(&[seed; 32]).public()
    }

    fn texts<const N: usize, const M: usize>(
        values: &hub_core::bounded::BoundedVec<BoundedString<N>, M>,
    ) -> Vec<&str> {
        values
            .as_slice()
            .iter()
            .map(BoundedString::as_str)
            .collect()
    }

    /// PRIV-2: a link or ticket handed to strangers carries the relay alone,
    /// never a public or LAN IP address.
    #[test]
    fn hint_from_an_endpoint_with_a_relay_drops_every_ip_address() {
        let id = endpoint_id(0x71);
        let address = IrohEndpointAddr::new(id)
            .with_ip_addr("127.0.0.1:9002".parse().unwrap())
            .with_ip_addr("203.0.113.7:4433".parse().unwrap())
            .with_relay_url("https://relay.example".parse().unwrap());

        let hint = ScopedEndpointHint::from_endpoint_addr(&address).unwrap();
        assert_eq!(
            hint.iroh_endpoint_id(),
            IrohEndpointId::from_bytes(*id.as_bytes())
        );
        assert!(hint.direct_addresses().is_empty());
        assert_eq!(texts(hint.relay_urls()), ["https://relay.example/"]);
        assert_eq!(
            hint.endpoint_addr().unwrap(),
            IrohEndpointAddr::new(id).with_relay_url("https://relay.example".parse().unwrap())
        );
    }

    /// A local-only endpoint has no relay to carry the first packets, so its
    /// direct addresses are all a link can offer.
    #[test]
    fn hint_from_a_local_only_endpoint_keeps_its_direct_addresses_sorted() {
        let id = endpoint_id(0x77);
        let address = IrohEndpointAddr::new(id)
            .with_ip_addr("127.0.0.1:9002".parse().unwrap())
            .with_ip_addr("127.0.0.1:9001".parse().unwrap());

        let hint = ScopedEndpointHint::from_endpoint_addr(&address).unwrap();
        assert_eq!(
            texts(hint.direct_addresses()),
            ["127.0.0.1:9001", "127.0.0.1:9002"]
        );
        assert!(hint.relay_urls().is_empty());
        assert_eq!(hint.endpoint_addr().unwrap(), address);
    }

    /// A privacy-mode device shares no hint naming an IP address: without a
    /// relay it has none to share, though its full address would name its LAN
    /// address, and so would a link or ticket made from it.
    #[tokio::test]
    async fn a_privacy_endpoints_own_hint_names_no_ip_address() {
        let endpoint = crate::privacy_test_endpoint::privacy_lan_endpoint(0x7d).await;
        let full = ScopedEndpointHint::from_endpoint_addr(&endpoint.addr()).unwrap();
        assert!(!full.direct_addresses().is_empty());
        assert_eq!(
            ScopedEndpointHint::of_local_endpoint(&endpoint),
            Err(ScopedEndpointHintError::NoAddress)
        );
        endpoint.close().await;
    }

    #[test]
    fn hint_from_an_id_only_address_is_refused() {
        assert_eq!(
            ScopedEndpointHint::from_endpoint_addr(&IrohEndpointAddr::new(endpoint_id(0x72))),
            Err(ScopedEndpointHintError::NoAddress)
        );
    }

    #[test]
    fn hint_with_more_addresses_than_it_holds_is_refused() {
        let address = (0..=ENDPOINT_DIRECT_ADDRESSES).fold(
            IrohEndpointAddr::new(endpoint_id(0x73)),
            |address, offset| {
                let port = 9_000 + u16::try_from(offset).expect("a small port offset");
                address.with_ip_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
            },
        );
        assert_eq!(
            ScopedEndpointHint::from_endpoint_addr(&address),
            Err(ScopedEndpointHintError::Limit(LimitError::Items {
                actual: ENDPOINT_DIRECT_ADDRESSES + 1,
                limit: ENDPOINT_DIRECT_ADDRESSES,
            }))
        );
    }

    /// `hub_core` checks everything else about a hint from a link.
    #[test]
    fn a_hint_whose_id_is_no_key_is_undialable() {
        let undialable_id = (0..=u8::MAX)
            .map(|byte| [byte; 32])
            .find(|bytes| iroh::EndpointId::from_bytes(bytes).is_err())
            .expect("some repeated byte is no curve point");
        let direct = BoundedString::new("127.0.0.1:9001".to_owned()).unwrap();
        let hint = |id: [u8; 32]| {
            LinkEndpointHint::new(
                IrohEndpointId::from_bytes(id),
                DirectAddresses::new(vec![direct.clone()]).unwrap(),
                RelayUrls::new(Vec::new()).unwrap(),
            )
            .unwrap()
        };
        assert!(ScopedEndpointHint::from_wire(hint(*endpoint_id(0x76).as_bytes())).is_ok());
        assert_eq!(
            ScopedEndpointHint::from_wire(hint(undialable_id)),
            Err(ScopedEndpointHintError::Undialable)
        );
    }
}
