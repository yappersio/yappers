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
//! [`ScopedEndpointHint::encode`]/[`ScopedEndpointHint::decode`] are the one
//! binary form both link codecs embed: the postcard encoding of the id and
//! the two lists -- the codec `hub_core::codec` already uses for every
//! canonical body, never a format invented here -- decoded against the
//! lists' own bounds, validated exactly like a freshly built hint, and
//! re-encoded to refuse a non-minimal length prefix, the same canonical
//! check `scoped_invite_link`'s own `decode_descriptor` makes.

use hub_core::{
    bounded::{BoundedString, LimitError},
    ids::IrohEndpointId,
    limits::{DIRECT_ADDRESS_STRING_BYTES, ENDPOINT_DIRECT_ADDRESSES, RELAY_URL_BYTES, RELAY_URLS},
    manifest::{DirectAddresses, RelayUrls},
};
use hub_net::{EndpointHintError, IrohEndpointAddr, endpoint_addr_from_hints};

/// A scoped Space device's dialable address (see this module's doc). Built
/// only through [`Self::from_endpoint_addr`] or decoded from a link, so
/// every value carries at least one direct address or relay URL, both lists
/// strictly sorted and unique, and every part parses as a dialable address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedEndpointHint {
    iroh_endpoint_id: IrohEndpointId,
    direct_addresses: DirectAddresses,
    relay_urls: RelayUrls,
}

impl ScopedEndpointHint {
    /// The most bytes [`Self::encode`] can produce: the id's fixed width,
    /// then each list's count prefix and every entry at its own length
    /// bound with its length prefix, as postcard's varints encode them
    /// (4,154 bytes today). A bound on the encoding, not on real addresses:
    /// a socket address's text is far shorter than a direct address's
    /// 256-byte bound.
    pub(crate) const MAX_ENCODED_BYTES: usize = IrohEndpointId::BYTE_LEN
        + postcard_varint_bytes(ENDPOINT_DIRECT_ADDRESSES)
        + ENDPOINT_DIRECT_ADDRESSES
            * (postcard_varint_bytes(DIRECT_ADDRESS_STRING_BYTES) + DIRECT_ADDRESS_STRING_BYTES)
        + postcard_varint_bytes(RELAY_URLS)
        + RELAY_URLS * (postcard_varint_bytes(RELAY_URL_BYTES) + RELAY_URL_BYTES);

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
        Self::new(
            IrohEndpointId::from_bytes(*address.id.as_bytes()),
            direct_addresses,
            relay_urls,
        )
    }

    #[must_use]
    pub const fn iroh_endpoint_id(&self) -> IrohEndpointId {
        self.iroh_endpoint_id
    }

    #[must_use]
    pub const fn direct_addresses(&self) -> &DirectAddresses {
        &self.direct_addresses
    }

    #[must_use]
    pub const fn relay_urls(&self) -> &RelayUrls {
        &self.relay_urls
    }

    /// The full address a redemption dials: the endpoint id plus every
    /// direct address and relay URL this hint carries, never the bare id
    /// alone (`session_runtime`'s own invite and join-link redemptions).
    pub fn endpoint_addr(&self) -> Result<IrohEndpointAddr, EndpointHintError> {
        endpoint_addr_from_hints(
            self.iroh_endpoint_id,
            &self.direct_addresses,
            &self.relay_urls,
        )
    }

    /// This hint's binary form inside a link (see this module's doc).
    pub(crate) fn encode(&self) -> Result<Vec<u8>, ScopedEndpointHintError> {
        encode_parts(
            self.iroh_endpoint_id,
            &self.direct_addresses,
            &self.relay_urls,
        )
    }

    /// Decodes one hint from the front of `bytes`, returning it and every
    /// byte after it. Fails closed on anything [`Self::encode`] could not
    /// have produced from a valid hint: a truncated or over-bound list, an
    /// entry that does not parse as an address, a list out of order or
    /// repeating an entry, no address at all, or a non-minimal length
    /// prefix.
    pub(crate) fn decode(bytes: &[u8]) -> Result<(Self, &[u8]), ScopedEndpointHintError> {
        let ((iroh_endpoint_id, direct_addresses, relay_urls), rest) =
            postcard::take_from_bytes::<(IrohEndpointId, DirectAddresses, RelayUrls)>(bytes)
                .map_err(|_| ScopedEndpointHintError::Malformed)?;
        let hint = Self::new(iroh_endpoint_id, direct_addresses, relay_urls)?;
        let consumed = bytes.len() - rest.len();
        if hint.encode()? != bytes[..consumed] {
            return Err(ScopedEndpointHintError::Malformed);
        }
        Ok((hint, rest))
    }

    /// Every construction path's own validation; see [`Self`]'s doc.
    fn new(
        iroh_endpoint_id: IrohEndpointId,
        direct_addresses: DirectAddresses,
        relay_urls: RelayUrls,
    ) -> Result<Self, ScopedEndpointHintError> {
        if direct_addresses.is_empty() && relay_urls.is_empty() {
            return Err(ScopedEndpointHintError::NoAddress);
        }
        if !strictly_sorted(direct_addresses.as_slice()) || !strictly_sorted(relay_urls.as_slice())
        {
            return Err(ScopedEndpointHintError::Malformed);
        }
        endpoint_addr_from_hints(iroh_endpoint_id, &direct_addresses, &relay_urls)
            .map_err(|_| ScopedEndpointHintError::Undialable)?;
        Ok(Self {
            iroh_endpoint_id,
            direct_addresses,
            relay_urls,
        })
    }
}

/// Why a [`ScopedEndpointHint`] could not be built or decoded (ADR 0055 plan
/// slice S17b).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedEndpointHintError {
    /// The endpoint has no direct address and no relay URL: a peer could
    /// only dial its bare id, which resolves nowhere without discovery.
    #[error("the endpoint has no direct address or relay URL to share")]
    NoAddress,
    /// The endpoint has more direct addresses or relay URLs, or a longer
    /// one, than a hint holds.
    #[error("the endpoint's addresses exceed what a hint can carry: {0}")]
    Limit(#[from] LimitError),
    /// Encoded hint bytes that do not decode, list an entry out of order or
    /// twice, or use a non-minimal length prefix.
    #[error("the endpoint hint is malformed or not canonical")]
    Malformed,
    /// The endpoint id is not a valid key, or an address or relay URL does
    /// not parse.
    #[error("the endpoint hint names no dialable address")]
    Undialable,
}

fn encode_parts(
    iroh_endpoint_id: IrohEndpointId,
    direct_addresses: &DirectAddresses,
    relay_urls: &RelayUrls,
) -> Result<Vec<u8>, ScopedEndpointHintError> {
    postcard::to_allocvec(&(iroh_endpoint_id, direct_addresses, relay_urls))
        .map_err(|_| ScopedEndpointHintError::Malformed)
}

fn strictly_sorted<const N: usize>(values: &[BoundedString<N>]) -> bool {
    values
        .windows(2)
        .all(|pair| pair[0].as_str() < pair[1].as_str())
}

/// Bytes postcard's variable-length integer takes for `value`: the count
/// prefix of each list and the length prefix of each entry
/// [`ScopedEndpointHint::encode`] writes.
const fn postcard_varint_bytes(value: usize) -> usize {
    let mut bytes = 1;
    let mut rest = value >> 7;
    while rest != 0 {
        bytes += 1;
        rest >>= 7;
    }
    bytes
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, SocketAddr};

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

    /// Hint bytes laid out exactly like [`ScopedEndpointHint::encode`]'s,
    /// but from unchecked parts, so a test can write what `encode` never
    /// would.
    fn raw_hint(iroh_endpoint_id: [u8; 32], direct: &[&str], relays: &[&str]) -> Vec<u8> {
        let iroh_endpoint_id = IrohEndpointId::from_bytes(iroh_endpoint_id);
        postcard::to_allocvec(&(iroh_endpoint_id, direct, relays)).expect("encode raw hint parts")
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

    #[test]
    fn encoded_hint_round_trips_and_leaves_what_follows_it() {
        let address = IrohEndpointAddr::new(endpoint_id(0x74))
            .with_relay_url("https://relay.example".parse().unwrap());
        let hint = ScopedEndpointHint::from_endpoint_addr(&address).unwrap();

        let mut bytes = hint.encode().unwrap();
        assert!(bytes.len() <= ScopedEndpointHint::MAX_ENCODED_BYTES);
        bytes.extend_from_slice(b"rest");
        let (decoded, rest) = ScopedEndpointHint::decode(&bytes).unwrap();
        assert_eq!(decoded, hint);
        assert_eq!(rest, b"rest");
    }

    #[test]
    fn max_encoded_bytes_is_the_encoding_at_every_bound() {
        let direct = BoundedString::new("a".repeat(DIRECT_ADDRESS_STRING_BYTES)).unwrap();
        let directs = DirectAddresses::new(vec![direct; ENDPOINT_DIRECT_ADDRESSES]).unwrap();
        let relay = BoundedString::new("a".repeat(RELAY_URL_BYTES)).unwrap();
        let relays = RelayUrls::new(vec![relay; RELAY_URLS]).unwrap();
        let encoded =
            encode_parts(IrohEndpointId::from_bytes([0x75; 32]), &directs, &relays).unwrap();
        assert_eq!(encoded.len(), ScopedEndpointHint::MAX_ENCODED_BYTES);
        assert_eq!(ScopedEndpointHint::MAX_ENCODED_BYTES, 4_154);
    }

    #[test]
    fn decode_refuses_what_encode_could_not_have_produced() {
        let id = *endpoint_id(0x76).as_bytes();
        let undialable_id = (0..=u8::MAX)
            .map(|byte| [byte; 32])
            .find(|bytes| iroh::EndpointId::from_bytes(bytes).is_err())
            .expect("some repeated byte is no curve point");
        let too_many = (0..=ENDPOINT_DIRECT_ADDRESSES)
            .map(|offset| format!("127.0.0.1:{}", 9_000 + offset))
            .collect::<Vec<_>>();
        let too_many = too_many.iter().map(String::as_str).collect::<Vec<_>>();
        let too_long = "1".repeat(DIRECT_ADDRESS_STRING_BYTES + 1);

        for (bytes, expected) in [
            (raw_hint(id, &[], &[]), ScopedEndpointHintError::NoAddress),
            (
                raw_hint(id, &["127.0.0.1:9002", "127.0.0.1:9001"], &[]),
                ScopedEndpointHintError::Malformed,
            ),
            (
                raw_hint(id, &["127.0.0.1:9001", "127.0.0.1:9001"], &[]),
                ScopedEndpointHintError::Malformed,
            ),
            (
                raw_hint(id, &too_many, &[]),
                ScopedEndpointHintError::Malformed,
            ),
            (
                raw_hint(id, &[too_long.as_str()], &[]),
                ScopedEndpointHintError::Malformed,
            ),
            (
                raw_hint(id, &["not an address"], &[]),
                ScopedEndpointHintError::Undialable,
            ),
            (
                raw_hint(id, &[], &["not a url"]),
                ScopedEndpointHintError::Undialable,
            ),
            (
                raw_hint(undialable_id, &["127.0.0.1:9001"], &[]),
                ScopedEndpointHintError::Undialable,
            ),
        ] {
            assert_eq!(
                ScopedEndpointHint::decode(&bytes).map(|(hint, _)| hint),
                Err(expected),
                "{bytes:?}"
            );
        }

        let valid = raw_hint(id, &["127.0.0.1:9001"], &[]);
        assert_eq!(
            ScopedEndpointHint::decode(&valid[..valid.len() - 1]).map(|(hint, _)| hint),
            Err(ScopedEndpointHintError::Malformed),
            "a truncated hint"
        );
        // The direct-address count (1, right after the 32-byte id) as a
        // two-byte varint postcard still reads as 1: only the re-encoding
        // check catches it.
        let mut overlong = valid[..32].to_vec();
        overlong.extend_from_slice(&[0x81, 0x00]);
        overlong.extend_from_slice(&valid[33..]);
        assert_eq!(
            ScopedEndpointHint::decode(&overlong).map(|(hint, _)| hint),
            Err(ScopedEndpointHintError::Malformed),
            "a non-minimal count prefix"
        );
    }
}
