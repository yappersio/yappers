//! The relays a privacy-mode endpoint may send through (R7-4, owner decision 2026-10-25).
//!
//! In privacy mode ([`crate::EndpointMode::RelayOnly`]) the relay is the one party that
//! sees the device's IP address, so the user picks it: the build's own relays
//! ([`super::default_relay_map`]), the user's own ([`super::CustomRelays`]), and the
//! pinned relays of the Spaces the user said to trust (the Space tier of
//! [`super::RelayChoice`], which the app fills with trusted Spaces alone in this mode),
//! and the relays the account's own other devices name in their signed routes
//! ([`trust_own_device_relays`]): another device of the user's runs on relays the user
//! chose there. A relay the user hands this device for one attempt, the one a pairing code
//! names that the user entered or scanned from another device of theirs, is trusted for
//! that attempt only ([`trust_relays_for_attempt`]). The relays in the endpoint's own relay
//! map are trusted too, whatever put them there:
//! its home relay is always one of them, the defaults while the custom relays' fallback
//! stands in, and n0's relays while the last resort does (`super::last_resort`).
//!
//! iroh 1.3 opens a relay connection for any relay URL a dial names toward a peer
//! (`iroh::socket::transports::relay::actor`, `RelayActor::active_relay_handle_for_endpoint`)
//! and offers no hook to refuse one, so a peer's own address (its device route, its
//! endpoint hint, its pkarr record) could make the device connect to a relay that peer
//! runs. The policy therefore works where every address reaches iroh: every dial of the
//! app goes through `crate::peer_protocol::connect_alpn`, and every address lookup
//! answer through `crate::endpoint`'s lookups, and both take untrusted relays out of the
//! address before iroh sees it (`super::unreachable::reachable_addr`, which applies this
//! beside the dead relays). A peer found on an untrusted relay alone is then dialed by
//! its bare id, which reaches it only over a trusted relay; otherwise it is unreachable
//! live from here, while it can still dial this device over the device's own relay.
//! iroh learns other relay paths only from packets a connected relay delivers, so none
//! outside the set. A privacy-mode endpoint has no IP transport, so no direct path
//! either.
//!
//! The policy is set when a relay-only endpoint binds (`crate::EndpointConfig::bind`) and
//! follows the relay choice and the own devices' relays the app hands
//! [`trust_relay_choice`] and [`trust_own_device_relays`] afterwards; a bind starts
//! afresh. An endpoint of another mode has none, and every relay passes. At most one
//! entry per bound relay-only endpoint id: the endpoint's shared relay map, the chosen
//! relays and the own devices' relays, a few dozen at most.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use iroh::{EndpointAddr, EndpointId, RelayMap, RelayUrl, TransportAddr};

use super::RelayChoice;

/// What one privacy-mode endpoint trusts.
#[derive(Debug)]
struct Trusted {
    /// The endpoint's own relay map, shared with it, so its changes count at once.
    own: RelayMap,
    /// The defaults and every relay of the user's choice, in the map or not.
    chosen: BTreeSet<RelayUrl>,
    /// The relays the account's own other devices name in their signed routes.
    own_devices: BTreeSet<RelayUrl>,
    /// The relays each running attempt the user started trusts, by its guard's token.
    attempts: BTreeMap<u64, BTreeSet<RelayUrl>>,
}

impl Trusted {
    fn allows(&self, relay: &RelayUrl) -> bool {
        self.chosen.contains(relay)
            || self.own_devices.contains(relay)
            || self.own.contains(relay)
            || self.attempts.values().any(|relays| relays.contains(relay))
    }
}

type Table = HashMap<EndpointId, Trusted>;

/// The relays `choice` trusts: the build's defaults and each relay of the choice.
fn chosen(choice: &RelayChoice) -> BTreeSet<RelayUrl> {
    let mut relays: BTreeSet<RelayUrl> = super::default_relay_map().urls();
    relays.extend(choice.preferred_urls());
    relays
}

/// `local`, bound in privacy mode on `own` with `choice`, sends only through trusted
/// relays from now on.
pub(crate) fn install(local: EndpointId, own: RelayMap, choice: &RelayChoice) {
    let chosen = chosen(choice);
    with_table(|table| {
        table.insert(
            local,
            Trusted {
                own,
                chosen,
                own_devices: BTreeSet::new(),
                attempts: BTreeMap::new(),
            },
        );
    });
}

/// `local` was bound again: it keeps no policy until its bind sets one.
pub(crate) fn forget_endpoint(local: EndpointId) {
    with_table(|table| table.remove(&local));
}

/// The privacy-mode endpoint `local` now runs on `choice`, as the app's relay plan
/// changed it (a Space trusted or no longer, its pins changed): it trusts that
/// choice's relays in place of the last. Nothing changes for an endpoint without a
/// policy, one of another mode.
pub fn trust_relay_choice(local: EndpointId, choice: &RelayChoice) {
    let next = chosen(choice);
    with_table(|table| {
        if let Some(trusted) = table.get_mut(&local) {
            trusted.chosen = next;
        }
    });
}

/// The privacy-mode endpoint `local` belongs to an account whose other devices name
/// `relays` in their own signed routes, as the app read them from the account's signed
/// manifest and device route records, never from a peer: it trusts those in place of the
/// last ones. Nothing changes for an endpoint without a policy.
pub fn trust_own_device_relays(local: EndpointId, relays: impl IntoIterator<Item = RelayUrl>) {
    let next: BTreeSet<RelayUrl> = relays.into_iter().collect();
    with_table(|table| {
        if let Some(trusted) = table.get_mut(&local) {
            trusted.own_devices = next;
        }
    });
}

/// Relays trusted for one attempt the user started; they stop being trusted when this
/// drops ([`trust_relays_for_attempt`]).
#[derive(Debug)]
#[must_use = "the relays are trusted only while the guard lives"]
pub struct AttemptRelayTrust {
    local: EndpointId,
    token: u64,
}

impl Drop for AttemptRelayTrust {
    fn drop(&mut self) {
        with_table(|table| {
            if let Some(trusted) = table.get_mut(&self.local) {
                trusted.attempts.remove(&self.token);
            }
        });
    }
}

/// The privacy-mode endpoint `local` trusts `relays` while the returned guard lives: for
/// one attempt the user started with them, such as the relay a pairing code names that the
/// user entered or scanned from another device of theirs. Nothing is trusted for an
/// endpoint without a policy, nor after a new bind of `local`.
pub fn trust_relays_for_attempt(
    local: EndpointId,
    relays: impl IntoIterator<Item = RelayUrl>,
) -> AttemptRelayTrust {
    static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    let relays: BTreeSet<RelayUrl> = relays.into_iter().collect();
    with_table(|table| {
        if let Some(trusted) = table.get_mut(&local) {
            trusted.attempts.insert(token, relays);
        }
    });
    AttemptRelayTrust { local, token }
}

/// Whether `local` may send through `relay`: always without a policy.
#[must_use]
pub(crate) fn is_trusted(local: EndpointId, relay: &RelayUrl) -> bool {
    with_table(|table| {
        table
            .get(&local)
            .is_none_or(|trusted| trusted.allows(relay))
    })
}

/// Whether `addr` names relays and `local` trusts none of them: the peer's known
/// route leaves this endpoint no relay to reach it by.
#[must_use]
pub fn names_only_untrusted_relays(local: EndpointId, addr: &EndpointAddr) -> bool {
    let mut relays = addr.relay_urls().peekable();
    relays.peek().is_some()
        && with_table(|table| {
            table
                .get(&local)
                .is_some_and(|trusted| relays.all(|relay| !trusted.allows(relay)))
        })
}

/// `addrs` without the relays `local` does not trust; unchanged without a policy.
pub(super) fn retain_trusted(local: EndpointId, addrs: &mut BTreeSet<TransportAddr>) {
    with_table(|table| {
        if let Some(trusted) = table.get(&local) {
            addrs.retain(
                |address| !matches!(address, TransportAddr::Relay(url) if !trusted.allows(url)),
            );
        }
    });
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
    use crate::relays::CustomRelays;

    fn url(text: &str) -> RelayUrl {
        text.parse().unwrap()
    }

    fn custom(urls: &[&str]) -> RelayChoice {
        RelayChoice::Custom(CustomRelays::parse(urls).unwrap())
    }

    /// The defaults, the user's own relays, a trusted Space's pin and whatever the
    /// endpoint's own map holds stay in a dialed address; a relay a peer named and
    /// nothing else trusts leaves it, while its direct address stays.
    #[test]
    fn a_privacy_dial_keeps_only_the_trusted_relays() {
        let local = SecretKey::from_bytes(&[0x71; 32]).public();
        let peer = SecretKey::from_bytes(&[0x72; 32]).public();
        let (own, pinned, theirs, standing_in) = (
            url("https://own.example.org"),
            url("https://space.example.org"),
            url("https://peer-chosen.example.org"),
            url("https://stand-in.example.org"),
        );
        let default = super::super::default_relay_map().urls::<Vec<_>>()[0].clone();
        let map = RelayMap::from_iter([own.clone()]);
        install(
            local,
            map.clone(),
            &custom(&[own.as_str()]).with_space_relays([pinned.clone()]),
        );
        let direct: SocketAddr = "192.0.2.1:4433".parse().unwrap();
        let mut addr = EndpointAddr::new(peer).with_ip_addr(direct);
        for relay in [&own, &pinned, &theirs, &default, &standing_in] {
            addr = addr.with_relay_url(relay.clone());
        }

        let mut addrs = addr.addrs.clone();
        retain_trusted(local, &mut addrs);
        let kept: BTreeSet<_> = addrs.iter().collect();
        assert!(kept.contains(&TransportAddr::Relay(own.clone())));
        assert!(kept.contains(&TransportAddr::Relay(pinned.clone())));
        assert!(kept.contains(&TransportAddr::Relay(default.clone())));
        assert!(kept.contains(&TransportAddr::Ip(direct)));
        assert!(!kept.contains(&TransportAddr::Relay(theirs.clone())));
        assert!(!kept.contains(&TransportAddr::Relay(standing_in.clone())));
        assert!(!is_trusted(local, &theirs));

        // A relay the endpoint's own map takes in (the last resort's) is trusted at once.
        map.insert(
            standing_in.clone(),
            std::sync::Arc::new(iroh::RelayConfig::from(standing_in.clone())),
        );
        assert!(is_trusted(local, &standing_in));

        // Another endpoint of the process has no policy: every relay passes.
        let other = SecretKey::from_bytes(&[0x73; 32]).public();
        assert!(is_trusted(other, &theirs));
        forget_endpoint(local);
        assert!(is_trusted(local, &theirs));
    }

    /// A Space's pin is trusted only while the choice carries it: once the app drops an
    /// untrusted Space from the choice, its relay leaves the set.
    #[test]
    fn a_space_pin_is_trusted_only_while_the_choice_names_it() {
        let local = SecretKey::from_bytes(&[0x74; 32]).public();
        let (own, pinned) = (
            url("https://own.example.org"),
            url("https://pin.example.org"),
        );
        let stored = custom(&[own.as_str()]);
        install(local, RelayMap::from_iter([own.clone()]), &stored);
        assert!(!is_trusted(local, &pinned));

        trust_relay_choice(local, &stored.with_space_relays([pinned.clone()]));
        assert!(is_trusted(local, &pinned));
        assert!(is_trusted(local, &own));

        trust_relay_choice(local, &stored);
        assert!(!is_trusted(local, &pinned));
        forget_endpoint(local);
    }

    /// A relay the account's own other device names is trusted, until the app hands a
    /// set without it; a new bind starts with none.
    #[test]
    fn the_own_devices_relays_are_trusted_as_the_app_names_them() {
        let local = SecretKey::from_bytes(&[0x77; 32]).public();
        let (own, sibling) = (
            url("https://own.example.org"),
            url("https://laptop-relay.example.org"),
        );
        let stored = custom(&[own.as_str()]);
        install(local, RelayMap::from_iter([own.clone()]), &stored);
        assert!(!is_trusted(local, &sibling));
        trust_own_device_relays(local, [sibling.clone()]);
        assert!(is_trusted(local, &sibling));
        // A relay choice change keeps them.
        trust_relay_choice(local, &stored);
        assert!(is_trusted(local, &sibling));
        trust_own_device_relays(local, []);
        assert!(!is_trusted(local, &sibling));
        trust_own_device_relays(local, [sibling.clone()]);
        install(local, RelayMap::from_iter([own.clone()]), &stored);
        assert!(!is_trusted(local, &sibling));
        forget_endpoint(local);
    }

    /// A relay trusted for an attempt is trusted while its guard lives, and only then;
    /// another attempt's guard keeps its own.
    #[test]
    fn an_attempts_relay_is_trusted_until_its_guard_drops() {
        let local = SecretKey::from_bytes(&[0x78; 32]).public();
        let own = url("https://own.example.org");
        let (code, other) = (
            url("https://joiner-relay.example.org"),
            url("https://second-joiner.example.org"),
        );
        install(
            local,
            RelayMap::from_iter([own.clone()]),
            &custom(&[own.as_str()]),
        );
        assert!(!is_trusted(local, &code));
        let attempt = trust_relays_for_attempt(local, [code.clone()]);
        let second = trust_relays_for_attempt(local, [other.clone()]);
        assert!(is_trusted(local, &code) && is_trusted(local, &other));
        drop(attempt);
        assert!(!is_trusted(local, &code));
        assert!(is_trusted(local, &other));
        drop(second);
        assert!(!is_trusted(local, &other));
        forget_endpoint(local);
    }

    #[test]
    fn a_route_on_untrusted_relays_alone_is_told_apart() {
        let local = SecretKey::from_bytes(&[0x75; 32]).public();
        let peer = SecretKey::from_bytes(&[0x76; 32]).public();
        let own = url("https://own.example.org");
        let theirs = url("https://theirs.example.org");
        let bare = EndpointAddr::new(peer);
        let foreign = EndpointAddr::new(peer).with_relay_url(theirs.clone());
        let mixed = foreign.clone().with_relay_url(own.clone());
        // Without a policy nothing is untrusted.
        assert!(!names_only_untrusted_relays(local, &foreign));

        install(
            local,
            RelayMap::from_iter([own.clone()]),
            &custom(&[own.as_str()]),
        );
        assert!(names_only_untrusted_relays(local, &foreign));
        assert!(!names_only_untrusted_relays(local, &mixed));
        assert!(!names_only_untrusted_relays(local, &bare));
        forget_endpoint(local);
    }
}
