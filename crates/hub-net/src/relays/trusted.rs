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
//! that attempt and toward its one peer only ([`trust_relays_for_attempt`]): another peer
//! naming the same relay is not dialed over it. The relays in the endpoint's own relay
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
//! relays and the own devices' relays, a few dozen at most. The entry goes once the
//! endpoint closes, unless a newer bind of the same id replaced it meanwhile.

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
    /// Which bind of the endpoint id installed this, so the close of an older bind never
    /// removes a newer one's policy.
    generation: u64,
    /// The endpoint's own relay map, shared with it, so its changes count at once.
    own: RelayMap,
    /// The defaults and every relay of the user's choice, in the map or not.
    chosen: BTreeSet<RelayUrl>,
    /// The relays the account's own other devices name in their signed routes.
    own_devices: BTreeSet<RelayUrl>,
    /// Each running attempt the user started, by its guard's token: its one peer and the
    /// relays trusted toward it.
    attempts: BTreeMap<u64, (EndpointId, BTreeSet<RelayUrl>)>,
}

impl Trusted {
    /// Whether `relay` may carry traffic toward `remote`; with no remote, toward any peer,
    /// which an attempt's relay never does.
    fn allows(&self, relay: &RelayUrl, remote: Option<EndpointId>) -> bool {
        self.chosen.contains(relay)
            || self.own_devices.contains(relay)
            || self.own.contains(relay)
            || remote.is_some_and(|remote| {
                self.attempts
                    .values()
                    .any(|(peer, relays)| *peer == remote && relays.contains(relay))
            })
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
/// relays from now on. Answers the bind's generation, for [`forget_bind`].
pub(crate) fn install(local: EndpointId, own: RelayMap, choice: &RelayChoice) -> u64 {
    static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
    let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
    let chosen = chosen(choice);
    with_table(|table| {
        table.insert(
            local,
            Trusted {
                generation,
                own,
                chosen,
                own_devices: BTreeSet::new(),
                attempts: BTreeMap::new(),
            },
        );
    });
    generation
}

/// `local` was bound again: it keeps no policy until its bind sets one.
pub(crate) fn forget_endpoint(local: EndpointId) {
    with_table(|table| table.remove(&local));
}

/// The bind of `local` that installed `generation` closed: its policy goes, unless a newer
/// bind of `local` installed its own meanwhile.
pub(crate) fn forget_bind(local: EndpointId, generation: u64) {
    with_table(|table| {
        if table
            .get(&local)
            .is_some_and(|trusted| trusted.generation == generation)
        {
            table.remove(&local);
        }
    });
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

/// The privacy-mode endpoint `local` trusts `relays` toward `remote` alone while the
/// returned guard lives: for one attempt the user started with that peer, such as the
/// relay a pairing code names that the user entered or scanned from another device of
/// theirs, toward the joiner the code names. Another peer naming the same relay is not
/// dialed over it. Nothing is trusted for an endpoint without a policy, nor after a new
/// bind of `local`.
pub fn trust_relays_for_attempt(
    local: EndpointId,
    remote: EndpointId,
    relays: impl IntoIterator<Item = RelayUrl>,
) -> AttemptRelayTrust {
    static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    let relays: BTreeSet<RelayUrl> = relays.into_iter().collect();
    with_table(|table| {
        if let Some(trusted) = table.get_mut(&local) {
            trusted.attempts.insert(token, (remote, relays));
        }
    });
    AttemptRelayTrust { local, token }
}

/// Whether `local` may send through `relay` toward any peer: always without a policy.
#[must_use]
pub(crate) fn is_trusted(local: EndpointId, relay: &RelayUrl) -> bool {
    with_table(|table| {
        table
            .get(&local)
            .is_none_or(|trusted| trusted.allows(relay, None))
    })
}

/// Whether `addr` names relays and `local` trusts none of them toward its peer: the
/// peer's known route leaves this endpoint no relay to reach it by.
#[must_use]
pub fn names_only_untrusted_relays(local: EndpointId, addr: &EndpointAddr) -> bool {
    let mut relays = addr.relay_urls().peekable();
    relays.peek().is_some()
        && with_table(|table| {
            table
                .get(&local)
                .is_some_and(|trusted| relays.all(|relay| !trusted.allows(relay, Some(addr.id))))
        })
}

/// `addrs`, toward the peer `remote`, without the relays `local` does not trust toward it;
/// unchanged without a policy.
pub(super) fn retain_trusted(
    local: EndpointId,
    remote: EndpointId,
    addrs: &mut BTreeSet<TransportAddr>,
) {
    with_table(|table| {
        if let Some(trusted) = table.get(&local) {
            addrs.retain(|address| {
                !matches!(address, TransportAddr::Relay(url)
                    if !trusted.allows(url, Some(remote)))
            });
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
        retain_trusted(local, peer, &mut addrs);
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

    /// A relay trusted for an attempt carries traffic toward that attempt's peer alone, while
    /// its guard lives: another peer naming the same relay leaves it out, and so does the
    /// peer once the guard dropped. Another attempt's guard keeps its own.
    #[test]
    fn an_attempts_relay_is_trusted_toward_its_peer_until_its_guard_drops() {
        let local = SecretKey::from_bytes(&[0x78; 32]).public();
        let joiner = SecretKey::from_bytes(&[0x79; 32]).public();
        let stranger = SecretKey::from_bytes(&[0x7a; 32]).public();
        let second_joiner = SecretKey::from_bytes(&[0x7b; 32]).public();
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
        let to = |peer: EndpointId, relay: &RelayUrl| {
            EndpointAddr::new(peer).with_relay_url(relay.clone())
        };
        assert!(names_only_untrusted_relays(local, &to(joiner, &code)));
        let attempt = trust_relays_for_attempt(local, joiner, [code.clone()]);
        let second = trust_relays_for_attempt(local, second_joiner, [other.clone()]);
        assert!(!names_only_untrusted_relays(local, &to(joiner, &code)));
        assert!(!names_only_untrusted_relays(
            local,
            &to(second_joiner, &other)
        ));
        // Toward any other peer, and toward no peer in particular, the relay stays untrusted.
        assert!(names_only_untrusted_relays(local, &to(stranger, &code)));
        assert!(names_only_untrusted_relays(local, &to(joiner, &other)));
        assert!(!is_trusted(local, &code));
        let mut addrs = to(stranger, &code).addrs;
        retain_trusted(local, stranger, &mut addrs);
        assert!(addrs.is_empty());
        let mut addrs = to(joiner, &code).addrs;
        retain_trusted(local, joiner, &mut addrs);
        assert_eq!(addrs.len(), 1);
        drop(attempt);
        assert!(names_only_untrusted_relays(local, &to(joiner, &code)));
        assert!(!names_only_untrusted_relays(
            local,
            &to(second_joiner, &other)
        ));
        drop(second);
        assert!(names_only_untrusted_relays(
            local,
            &to(second_joiner, &other)
        ));
        forget_endpoint(local);
    }

    /// The close of a bind removes its policy, but never a newer bind's of the same id.
    #[test]
    fn a_closed_bind_forgets_only_its_own_policy() {
        let local = SecretKey::from_bytes(&[0x7c; 32]).public();
        let (own, theirs) = (
            url("https://own.example.org"),
            url("https://theirs.example.org"),
        );
        let stored = custom(&[own.as_str()]);
        let old = install(local, RelayMap::from_iter([own.clone()]), &stored);
        let new = install(local, RelayMap::from_iter([own.clone()]), &stored);
        forget_bind(local, old);
        assert!(
            !is_trusted(local, &theirs),
            "the newer bind keeps its policy"
        );
        forget_bind(local, new);
        assert!(is_trusted(local, &theirs), "no policy once the bind closed");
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
