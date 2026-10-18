//! The relays an endpoint must not send through while the last resort stands in for them
//! (Wave R3): ours, which a probe found dead.
//!
//! iroh 1.3 sends a dial's first packets to every path it knows toward the peer, and its
//! relay actor forwards relay datagrams one at a time: a datagram for a relay that does not
//! answer waits until that relay's queue drains, and every relay datagram behind it waits
//! too (`iroh::socket::transports::relay::actor`, `RelayActor::try_send_datagram`). One path
//! over a dead relay, from a stored route, a peer's old record or our own relay hint, so
//! holds up the dial over the relay that works, and every other relay send of the
//! endpoint with it. Such a relay is therefore taken out of every address the endpoint
//! dials ([`reachable_addr`], from `crate::peer_protocol::connect_alpn`) or looks up
//! (`crate::endpoint`'s lookups). A peer still found there only is then dialed by its bare
//! id, which the lookups answer.
//!
//! This leaves out new paths only: iroh keeps every relay path it learned toward a peer
//! while it uses the peer and a minute after, and the datagrams already queued for the
//! dead relay when the last resort comes in, offering no way to drop either. Only a new
//! bind clears them.
//!
//! The set is per local endpoint, set when the last resort comes in and cleared when it
//! goes, when its monitor stops, and when the endpoint is bound again: at most one entry
//! per bound endpoint, each at most the endpoint's own relays.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Mutex, OnceLock, PoisonError},
};

use iroh::{EndpointAddr, EndpointId, RelayUrl, TransportAddr};

/// `local` must not send through `relays` from now on.
pub(crate) fn set_unreachable(local: EndpointId, relays: impl IntoIterator<Item = RelayUrl>) {
    let relays: BTreeSet<RelayUrl> = relays.into_iter().collect();
    with_table(|table| {
        if relays.is_empty() {
            table.remove(&local);
        } else {
            table.insert(local, relays);
        }
    });
}

/// `local` may send through every relay again.
pub(crate) fn clear_unreachable(local: EndpointId) {
    with_table(|table| table.remove(&local));
}

/// Whether `local` must not send through `relay`.
#[must_use]
pub(crate) fn is_unreachable(local: EndpointId, relay: &RelayUrl) -> bool {
    with_table(|table| {
        table
            .get(&local)
            .is_some_and(|relays| relays.contains(relay))
    })
}

/// `addr` without the relays `local` must not send through; unchanged while there are none.
#[must_use]
pub(crate) fn reachable_addr(local: EndpointId, mut addr: EndpointAddr) -> EndpointAddr {
    with_table(|table| {
        if let Some(relays) = table.get(&local) {
            addr.addrs.retain(
                |address| !matches!(address, TransportAddr::Relay(url) if relays.contains(url)),
            );
        }
    });
    addr
}

fn with_table<T>(operation: impl FnOnce(&mut HashMap<EndpointId, BTreeSet<RelayUrl>>) -> T) -> T {
    static TABLE: OnceLock<Mutex<HashMap<EndpointId, BTreeSet<RelayUrl>>>> = OnceLock::new();
    let table = TABLE.get_or_init(Mutex::default);
    operation(&mut table.lock().unwrap_or_else(PoisonError::into_inner))
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use iroh::SecretKey;

    use super::*;

    fn url(text: &str) -> RelayUrl {
        text.parse().unwrap()
    }

    #[test]
    fn a_dead_relay_leaves_the_dialed_address_and_comes_back_once_cleared() {
        let local = SecretKey::from_bytes(&[0x61; 32]).public();
        let other = SecretKey::from_bytes(&[0x62; 32]).public();
        let peer = SecretKey::from_bytes(&[0x63; 32]).public();
        let (dead, alive) = (
            url("https://dead.example.org"),
            url("https://alive.example.org"),
        );
        let direct: SocketAddr = "192.0.2.1:4433".parse().unwrap();
        let addr = EndpointAddr::new(peer)
            .with_relay_url(dead.clone())
            .with_relay_url(alive.clone())
            .with_ip_addr(direct);

        set_unreachable(local, [dead.clone()]);
        assert!(is_unreachable(local, &dead));
        assert!(!is_unreachable(local, &alive));
        let reachable = reachable_addr(local, addr.clone());
        assert_eq!(reachable.relay_urls().collect::<Vec<_>>(), vec![&alive]);
        assert_eq!(reachable.ip_addrs().collect::<Vec<_>>(), vec![&direct]);
        // Another endpoint of the process keeps every path.
        assert_eq!(reachable_addr(other, addr.clone()), addr);

        clear_unreachable(local);
        assert!(!is_unreachable(local, &dead));
        assert_eq!(reachable_addr(local, addr.clone()), addr);
    }
}
