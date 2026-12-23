//! The relays an endpoint must not send through (Wave R3): ours while the last resort
//! stands in for them, and the custom ones while their fallback has dropped them. In
//! privacy mode every relay the user did not choose joins them (`super::trusted`, R7-4).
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
//! The sets are per local endpoint and per monitor ([`DeadBy`]): the last resort's, set
//! when it comes in and cleared when it goes or its monitor stops, and the custom relays'
//! fallback's, set when it drops them and cleared when they come back. A bind starts
//! afresh. At most two sets per bound endpoint, each at most the endpoint's own relays.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Mutex, OnceLock, PoisonError},
};

use iroh::{EndpointAddr, EndpointId, RelayUrl, TransportAddr};

/// Which monitor found the relays dead; each sets and clears its own, and a relay either
/// names is avoided.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DeadBy {
    /// The last resort stands in for ours (`super::last_resort`).
    LastResort,
    /// The custom relays' fallback found them down (`super::fallback`).
    Fallback,
    /// A probe found one of our relays dead while another is the connected home relay
    /// (`super::liveness`).
    Liveness,
    /// It kept the endpoint from any home relay while another of ours answers
    /// (`super::stranded`).
    Stranded,
}

type Table = HashMap<EndpointId, BTreeMap<DeadBy, BTreeSet<RelayUrl>>>;

/// `local` must not send through `relays`, as `by` found them, from now on, in place of
/// what `by` named before.
pub(crate) fn set_unreachable(
    local: EndpointId,
    by: DeadBy,
    relays: impl IntoIterator<Item = RelayUrl>,
) {
    let relays: BTreeSet<RelayUrl> = relays.into_iter().collect();
    with_table(|table| {
        if relays.is_empty() {
            remove(table, local, by);
        } else {
            table.entry(local).or_default().insert(by, relays);
        }
    });
}

/// `local` may send again through what `by` named.
pub(crate) fn clear_unreachable(local: EndpointId, by: DeadBy) {
    with_table(|table| remove(table, local, by));
}

pub(crate) fn known_dead(local: EndpointId, by: DeadBy) -> BTreeSet<RelayUrl> {
    with_table(|table| {
        table
            .get(&local)
            .and_then(|sets| sets.get(&by))
            .cloned()
            .unwrap_or_default()
    })
}

/// `local` was bound again: it avoids nothing until a monitor says so.
pub(crate) fn forget_endpoint(local: EndpointId) {
    with_table(|table| table.remove(&local));
}

/// Whether a monitor found `relay` dead for `local`; no network I/O.
#[must_use]
pub(crate) fn is_dead(local: EndpointId, relay: &RelayUrl) -> bool {
    with_table(|table| {
        table
            .get(&local)
            .is_some_and(|sets| sets.values().any(|relays| relays.contains(relay)))
    })
}

/// Whether `local` must not send through `relay`: a monitor found it dead, or its relay
/// policy does not trust it (`super::trusted`), in privacy mode or without a running bind.
#[must_use]
pub(crate) fn is_unreachable(local: EndpointId, relay: &RelayUrl) -> bool {
    is_dead(local, relay) || !super::trusted::is_trusted(local, relay)
}

/// `addr` without the relays `local` must not send through: the dead ones, and those its
/// relay policy does not trust (`super::trusted`), every relay without a running bind;
/// unchanged while there are none.
#[must_use]
pub(crate) fn reachable_addr(local: EndpointId, mut addr: EndpointAddr) -> EndpointAddr {
    with_table(|table| {
        if let Some(sets) = table.get(&local) {
            addr.addrs.retain(|address| {
                !matches!(address, TransportAddr::Relay(url)
                    if sets.values().any(|relays| relays.contains(url)))
            });
        }
    });
    super::trusted::retain_trusted(local, addr.id, &mut addr.addrs);
    addr
}

fn remove(table: &mut Table, local: EndpointId, by: DeadBy) {
    if let Some(sets) = table.get_mut(&local) {
        sets.remove(&by);
        if sets.is_empty() {
            table.remove(&local);
        }
    }
}

fn with_table<T>(operation: impl FnOnce(&mut Table) -> T) -> T {
    static TABLE: OnceLock<Mutex<Table>> = OnceLock::new();
    let table = TABLE.get_or_init(Mutex::default);
    operation(&mut table.lock().unwrap_or_else(PoisonError::into_inner))
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use iroh::SecretKey;

    use super::*;
    use crate::relays::{RelayChoice, trusted};

    fn url(text: &str) -> RelayUrl {
        text.parse().unwrap()
    }

    /// A running bind of `local` outside privacy mode, which trusts every relay.
    fn public_bind(local: EndpointId) -> trusted::BindPolicy {
        trusted::install(local, None, &RelayChoice::Default)
    }

    #[test]
    fn a_dead_relay_leaves_the_dialed_address_and_comes_back_once_cleared() {
        let local = SecretKey::from_bytes(&[0x61; 32]).public();
        let other = SecretKey::from_bytes(&[0x62; 32]).public();
        let peer = SecretKey::from_bytes(&[0x63; 32]).public();
        let _binds = (public_bind(local), public_bind(other));
        let (dead, alive) = (
            url("https://dead.example.org"),
            url("https://alive.example.org"),
        );
        let direct: SocketAddr = "192.0.2.1:4433".parse().unwrap();
        let addr = EndpointAddr::new(peer)
            .with_relay_url(dead.clone())
            .with_relay_url(alive.clone())
            .with_ip_addr(direct);

        set_unreachable(local, DeadBy::LastResort, [dead.clone()]);
        assert!(is_unreachable(local, &dead));
        assert!(!is_unreachable(local, &alive));
        let reachable = reachable_addr(local, addr.clone());
        assert_eq!(reachable.relay_urls().collect::<Vec<_>>(), vec![&alive]);
        assert_eq!(reachable.ip_addrs().collect::<Vec<_>>(), vec![&direct]);
        // Another endpoint of the process keeps every path.
        assert_eq!(reachable_addr(other, addr.clone()), addr);

        clear_unreachable(local, DeadBy::LastResort);
        assert!(!is_unreachable(local, &dead));
        assert_eq!(reachable_addr(local, addr.clone()), addr);
    }

    /// Each monitor clears only what it named: a relay the other still names stays out.
    #[test]
    fn the_fallback_and_the_last_resort_keep_their_own_dead_relays() {
        let local = SecretKey::from_bytes(&[0x66; 32]).public();
        let _bind = public_bind(local);
        let (custom, ours) = (
            url("https://custom.example.org"),
            url("https://ours.example.org"),
        );
        set_unreachable(local, DeadBy::Fallback, [custom.clone()]);
        set_unreachable(local, DeadBy::LastResort, [custom.clone(), ours.clone()]);
        clear_unreachable(local, DeadBy::LastResort);
        assert!(is_unreachable(local, &custom));
        assert!(!is_unreachable(local, &ours));
        clear_unreachable(local, DeadBy::Fallback);
        assert!(!is_unreachable(local, &custom));
        set_unreachable(local, DeadBy::Fallback, [custom.clone()]);
        forget_endpoint(local);
        assert!(!is_unreachable(local, &custom));
    }
}
