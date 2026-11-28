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
//! map are trusted too, whatever put them there: its home relay is always one of them, and
//! the defaults while the custom relays' fallback stands in. n0's public relays never are,
//! not even as the last resort (owner decision 2026-10-30), whether the map, an own
//! device's route or a pairing code names one (`super::is_n0_relay`, told by host), unless
//! the user chose that relay: one of their own, or a pin of a Space they trust. This only
//! filters the addresses a dial names; the endpoint's own relay map, where iroh elects the
//! home relay, never gains n0's relays because nothing adds them in privacy mode
//! (`super::last_resort_allowed`).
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
//! outside the set. A privacy-mode endpoint's only IP sockets are on its private
//! interface addresses (`crate::endpoint`'s `private_lan`), so its one direct path is one
//! on the local network.
//!
//! Every bind of an endpoint sets a policy for its endpoint id (`crate::EndpointConfig::bind`)
//! from before the endpoint runs until it closes ([`BindPolicy`]): every relay in another
//! mode, the trusted ones in privacy mode, which then follow the relay choice and the own
//! devices' relays the app hands [`trust_relay_choice`] and [`trust_own_device_relays`]
//! (only a privacy runtime may: each call reaches every running privacy bind of the id); a
//! bind starts afresh. The table fails closed: an id without a running bind trusts no
//! relay, and while several binds of one id run, a relay must pass each of their policies,
//! so a bind of the same id in another mode never opens a privacy endpoint's relays, and no
//! bind's close removes another's policy. The accepted cost: while a privacy bind of an id
//! runs, a bind of that id in another mode is held to the privacy bind's relays too
//! ([`install`] warns when such binds meet). One entry per running bind: a privacy one
//! holds the endpoint's shared relay map, the chosen relays and the own devices' relays, a
//! few dozen at most.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMap, RelayUrl, TransportAddr};

use super::RelayChoice;

/// What one bind of an endpoint may send through.
#[derive(Debug)]
enum Policy {
    /// Every relay: a bind outside privacy mode. It still knows the relays its user chose (the
    /// build's defaults and the relay choice it was bound with), for a dial nobody asked for
    /// ([`is_chosen_relay`]).
    Any { chosen: BTreeSet<RelayUrl> },
    /// Privacy mode: the relays its user chose alone.
    Trusted(Trusted),
}

impl Policy {
    fn allows(&self, relay: &RelayUrl, remote: Option<EndpointId>) -> bool {
        match self {
            Self::Any { .. } => true,
            Self::Trusted(trusted) => trusted.allows(relay, remote),
        }
    }

    /// Whether this bind's user chose `relay`, toward any peer.
    fn chose(&self, relay: &RelayUrl) -> bool {
        match self {
            Self::Any { chosen } => chosen.contains(relay),
            Self::Trusted(trusted) => trusted.allows(relay, None),
        }
    }
}

/// What one privacy-mode bind trusts.
#[derive(Debug)]
struct Trusted {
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
            || (!super::is_n0_relay(relay)
                && (self.own_devices.contains(relay)
                    || self.own.contains(relay)
                    || remote.is_some_and(|remote| {
                        self.attempts
                            .values()
                            .any(|(peer, relays)| *peer == remote && relays.contains(relay))
                    })))
    }
}

/// The running binds of each endpoint id, by the generation [`install`] gave each. An id's
/// map is never empty: the close of its last bind removes the id.
type Table = HashMap<EndpointId, BTreeMap<u64, Policy>>;

/// Whether every running bind of `local` lets `relay` carry traffic toward `remote`: never
/// without one.
fn allows(table: &Table, local: EndpointId, relay: &RelayUrl, remote: Option<EndpointId>) -> bool {
    table
        .get(&local)
        .is_some_and(|binds| binds.values().all(|policy| policy.allows(relay, remote)))
}

/// Whether a bind of `local` runs in privacy mode now (what [`crate::shareable_addr`] asks).
pub(crate) fn runs_in_privacy_mode(local: EndpointId) -> bool {
    with_table(|table| {
        table.get(&local).is_some_and(|binds| {
            binds
                .values()
                .any(|policy| matches!(policy, Policy::Trusted(_)))
        })
    })
}

/// The relays `choice` trusts: the build's defaults and each relay of the choice.
fn chosen(choice: &RelayChoice) -> BTreeSet<RelayUrl> {
    let mut relays: BTreeSet<RelayUrl> = super::default_relay_map().urls();
    relays.extend(choice.preferred_urls());
    relays
}

/// A bind of `local` sets its policy while the returned guard lives: in privacy mode, on its
/// relay map `own` with `choice`, the trusted relays alone; in another mode (no `own`),
/// every relay.
pub(crate) fn install(
    local: EndpointId,
    own: Option<RelayMap>,
    choice: &RelayChoice,
) -> BindPolicy {
    static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
    let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
    let privacy = own.is_some();
    let policy = own.map_or_else(
        || Policy::Any {
            chosen: chosen(choice),
        },
        |own| {
            Policy::Trusted(Trusted {
                own,
                chosen: chosen(choice),
                own_devices: BTreeSet::new(),
                attempts: BTreeMap::new(),
            })
        },
    );
    let modes_meet = with_table(|table| {
        let binds = table.entry(local).or_default();
        let meet = binds
            .values()
            .any(|running| matches!(running, Policy::Trusted(_)) != privacy);
        binds.insert(generation, policy);
        meet
    });
    if modes_meet {
        tracing::warn!(
            generation,
            privacy,
            "a bind starts while a bind of its endpoint id runs in another mode: both keep to \
             the privacy bind's relays until it closes"
        );
    }
    BindPolicy { local, generation }
}

/// One bind's policy ([`install`]): it goes when this drops, and no other bind's with it.
#[derive(Debug)]
#[must_use = "the policy holds only while the guard lives"]
pub(crate) struct BindPolicy {
    local: EndpointId,
    generation: u64,
}

impl BindPolicy {
    /// Keeps the policy until `endpoint` starts closing (an account switch, a network stop)
    /// or the runtime it runs on stops; the task holds no clone of the endpoint.
    pub(crate) fn hold_until_closed(self, endpoint: &Endpoint) {
        let closed = endpoint.closed();
        tokio::spawn(async move {
            closed.await;
            drop(self);
        });
    }
}

impl Drop for BindPolicy {
    fn drop(&mut self) {
        with_table(|table| {
            if let Some(binds) = table.get_mut(&self.local) {
                binds.remove(&self.generation);
                if binds.is_empty() {
                    table.remove(&self.local);
                }
            }
        });
    }
}

/// Applies `change` to each running privacy-mode bind of `local`.
fn for_each_trusted(local: EndpointId, mut change: impl FnMut(&mut Trusted)) {
    with_table(|table| {
        let Some(binds) = table.get_mut(&local) else {
            return;
        };
        for policy in binds.values_mut() {
            if let Policy::Trusted(trusted) = policy {
                change(trusted);
            }
        }
    });
}

/// The privacy-mode endpoint `local` now runs on `choice`, as the app's relay plan
/// changed it (a Space trusted or no longer, its pins changed): every running privacy
/// bind of `local` trusts that choice's relays in place of the last, so only a privacy
/// runtime's choice may come here. Nothing changes for a bind of another mode.
pub fn trust_relay_choice(local: EndpointId, choice: &RelayChoice) {
    let next = chosen(choice);
    for_each_trusted(local, |trusted| trusted.chosen.clone_from(&next));
}

/// The privacy-mode endpoint `local` belongs to an account whose other devices name
/// `relays` in their own signed routes, as the app read them from the account's signed
/// manifest and device route records, never from a peer: every running privacy bind of
/// `local` trusts those in place of the last ones, so only a privacy runtime may hand
/// them. Nothing changes for a bind of another mode.
pub fn trust_own_device_relays(local: EndpointId, relays: impl IntoIterator<Item = RelayUrl>) {
    let next: BTreeSet<RelayUrl> = relays.into_iter().collect();
    for_each_trusted(local, |trusted| trusted.own_devices.clone_from(&next));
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
        for_each_trusted(self.local, |trusted| {
            trusted.attempts.remove(&self.token);
        });
    }
}

/// The privacy-mode endpoint `local` trusts `relays` toward `remote` alone while the
/// returned guard lives: for one attempt the user started with that peer, such as the
/// relay a pairing code names that the user entered or scanned from another device of
/// theirs, toward the joiner the code names. Another peer naming the same relay is not
/// dialed over it. Nothing is trusted for a bind of another mode, nor for a bind of
/// `local` that starts later.
pub fn trust_relays_for_attempt(
    local: EndpointId,
    remote: EndpointId,
    relays: impl IntoIterator<Item = RelayUrl>,
) -> AttemptRelayTrust {
    static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    let relays: BTreeSet<RelayUrl> = relays.into_iter().collect();
    for_each_trusted(local, |trusted| {
        trusted.attempts.insert(token, (remote, relays.clone()));
    });
    AttemptRelayTrust { local, token }
}

/// The close code of a connection [`close_untrusted_relay_paths`] ends.
const UNTRUSTED_RELAY_CLOSE: u32 = 0x7274;

/// The privacy-mode endpoint `local`'s relay set shrank (a Space no longer trusted, its pin
/// gone from the relay map): every open connection of it that still holds a path through a
/// relay it no longer trusts toward that connection's peer is closed. The policy above only
/// filters the addresses a dial names, and iroh keeps a connection's relay path, with its
/// relay connection, for as long as the connection lives, so without this a peer reached
/// over an un-trusted relay would keep being reached over it. Each protocol dials again on
/// its own, over the relays still trusted. Nothing is closed for a bind of another mode.
/// Returns how many connections it closed.
pub fn close_untrusted_relay_paths(local: EndpointId) -> usize {
    if !runs_in_privacy_mode(local) {
        return 0;
    }
    let mut closed = 0;
    for connection in crate::connection_observer::live_connections(local) {
        let remote = connection.remote_id();
        let untrusted = connection.paths().iter().any(|path| {
            matches!(path.remote_addr(), TransportAddr::Relay(url)
                if !with_table(|table| allows(table, local, url, Some(remote))))
        });
        if untrusted {
            connection.close(
                iroh::endpoint::VarInt::from_u32(UNTRUSTED_RELAY_CLOSE),
                b"relay no longer trusted",
            );
            closed += 1;
        }
    }
    closed
}

/// Whether `local` may send through `relay` toward any peer: never without a running bind.
#[must_use]
pub(crate) fn is_trusted(local: EndpointId, relay: &RelayUrl) -> bool {
    with_table(|table| allows(table, local, relay, None))
}

/// M-06: whether every running bind of `local` has its user's choice behind `relay`: the
/// build's defaults, the user's own relays and the pins of its relay choice, or, in privacy
/// mode, what that bind trusts toward any peer. Never one a peer's address alone named, nor
/// without a running bind. A dial nobody asked for (an invite card's automatic preview) goes
/// through no other relay (`crate::may_dial_unasked`).
#[must_use]
pub fn is_chosen_relay(local: EndpointId, relay: &RelayUrl) -> bool {
    with_table(|table| {
        table
            .get(&local)
            .is_some_and(|binds| binds.values().all(|policy| policy.chose(relay)))
    })
}

/// Whether `addr` names relays and `local` trusts none of them toward its peer: the
/// peer's known route leaves this endpoint no relay to reach it by.
#[must_use]
pub fn names_only_untrusted_relays(local: EndpointId, addr: &EndpointAddr) -> bool {
    let mut relays = addr.relay_urls().peekable();
    relays.peek().is_some()
        && with_table(|table| relays.all(|relay| !allows(table, local, relay, Some(addr.id))))
}

/// `addrs`, toward the peer `remote`, without the relays `local` does not trust toward it:
/// every relay without a running bind of `local`.
pub(super) fn retain_trusted(
    local: EndpointId,
    remote: EndpointId,
    addrs: &mut BTreeSet<TransportAddr>,
) {
    with_table(|table| {
        addrs.retain(|address| {
            !matches!(address, TransportAddr::Relay(url)
                if !allows(table, local, url, Some(remote)))
        });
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
        let _policy = install(
            local,
            Some(map.clone()),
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
    }

    /// An endpoint id without a running bind trusts no relay, not even the defaults or one
    /// the app trusts for it meanwhile: a dial of it keeps a peer's direct address alone.
    /// Once a bind of it closed, it is so again.
    #[test]
    fn an_endpoint_without_a_running_bind_trusts_no_relay() {
        let local = SecretKey::from_bytes(&[0x73; 32]).public();
        let peer = SecretKey::from_bytes(&[0x7e; 32]).public();
        let (own, theirs) = (
            url("https://own.example.org"),
            url("https://theirs.example.org"),
        );
        let default = super::super::default_relay_map().urls::<Vec<_>>()[0].clone();
        let direct: SocketAddr = "192.0.2.1:4433".parse().unwrap();
        let addr = [&own, &default, &theirs].into_iter().fold(
            EndpointAddr::new(peer).with_ip_addr(direct),
            |addr, relay| addr.with_relay_url(relay.clone()),
        );
        let trusts_none = || {
            let mut addrs = addr.addrs.clone();
            retain_trusted(local, peer, &mut addrs);
            assert_eq!(addrs, BTreeSet::from([TransportAddr::Ip(direct)]));
            assert!(names_only_untrusted_relays(local, &addr));
            assert!(!is_trusted(local, &own) && !is_trusted(local, &default));
        };
        trusts_none();
        trust_relay_choice(local, &custom(&[theirs.as_str()]));
        trust_own_device_relays(local, [theirs.clone()]);
        let _attempt = trust_relays_for_attempt(local, peer, [theirs.clone()]);
        trusts_none();

        let policy = install(
            local,
            Some(RelayMap::from_iter([own.clone()])),
            &custom(&[own.as_str()]),
        );
        assert!(is_trusted(local, &own));
        assert!(
            !is_trusted(local, &theirs),
            "what the app trusted before the bind does not carry into it"
        );
        drop(policy);
        trusts_none();
    }

    /// R7-4 (owner decision 2026-10-30): a privacy bind never trusts n0's relays, whether
    /// its own map, an own device's route or a pairing code names one, however the URL is
    /// written (another iroh's form of the host, a path, a port, a staging host); only one
    /// the user chose is.
    #[test]
    fn a_privacy_bind_never_trusts_n0s_relays_unless_the_user_chose_one() {
        let local = SecretKey::from_bytes(&[0x7d; 32]).public();
        let peer = SecretKey::from_bytes(&[0x7e; 32]).public();
        let n0: Vec<RelayUrl> = super::super::n0_relay_map().urls();
        let (named, chosen) = (n0[0].clone(), n0[1].clone());
        let host = named
            .host_str()
            .unwrap()
            .trim_end_matches('.')
            .to_uppercase();
        let variant = url(&format!("https://{host}:8443/relay"));
        let staging: Vec<RelayUrl> = iroh::defaults::staging::default_relay_map().urls();
        let own = url("https://own.example.org");
        let _policy = install(
            local,
            Some(RelayMap::from_iter([own.clone(), named.clone()])),
            &custom(&[own.as_str()]),
        );
        trust_own_device_relays(local, [variant.clone(), staging[0].clone()]);
        let _attempt = trust_relays_for_attempt(local, peer, [named.clone(), variant.clone()]);
        assert!(is_trusted(local, &own));
        for relay in [&named, &variant, &staging[0]] {
            assert!(!is_trusted(local, relay), "{relay}");
            assert!(names_only_untrusted_relays(
                local,
                &EndpointAddr::new(peer).with_relay_url(relay.clone())
            ));
        }
        // A Space the user trusts pins one.
        trust_relay_choice(
            local,
            &custom(&[own.as_str()]).with_space_relays([chosen.clone()]),
        );
        assert!(
            is_trusted(local, &chosen),
            "a relay the user chose is theirs"
        );
        assert!(!is_trusted(local, &named));
    }

    /// A bind outside privacy mode trusts every relay, whatever the app hands the
    /// privacy-mode trust of its id.
    #[test]
    fn a_bind_of_another_mode_trusts_every_relay() {
        let local = SecretKey::from_bytes(&[0x6c; 32]).public();
        let peer = SecretKey::from_bytes(&[0x6d; 32]).public();
        let theirs = url("https://theirs.example.org");
        let stored = custom(&["https://own.example.org"]);
        let _policy = install(local, None, &stored);
        trust_relay_choice(local, &stored);
        trust_own_device_relays(local, []);
        let route = EndpointAddr::new(peer).with_relay_url(theirs.clone());
        assert!(is_trusted(local, &theirs));
        assert!(!names_only_untrusted_relays(local, &route));
        let mut addrs = route.addrs.clone();
        retain_trusted(local, peer, &mut addrs);
        assert_eq!(addrs, route.addrs);
    }

    /// M-06: in either mode, a dial nobody asked for may use the build's relays and the
    /// user's own, never one a peer named alone, and no relay without a running bind.
    #[test]
    fn only_a_relay_the_user_chose_is_chosen() {
        let default = super::super::default_relay_map().urls::<Vec<_>>()[0].clone();
        let own = url("https://own.example.org");
        let theirs = url("https://theirs.example.org");
        let stored = custom(&[own.as_str()]);
        let standard = SecretKey::from_bytes(&[0x7a; 32]).public();
        assert!(!is_chosen_relay(standard, &default), "no running bind");
        let _standard = install(standard, None, &stored);
        let private = SecretKey::from_bytes(&[0x7b; 32]).public();
        let _private = install(private, Some(RelayMap::from_iter([own.clone()])), &stored);
        for local in [standard, private] {
            assert!(is_chosen_relay(local, &default));
            assert!(is_chosen_relay(local, &own));
            assert!(!is_chosen_relay(local, &theirs));
        }
    }

    /// While binds of one id run in privacy mode and in another, bound and closed in either
    /// order, the id sends through the privacy bind's trusted relays alone: a relay only a
    /// peer names stays out until the privacy bind itself closes, and the other bind's close
    /// leaves its policy in place.
    #[test]
    fn a_bind_of_another_mode_never_opens_a_privacy_binds_relays() {
        let local = SecretKey::from_bytes(&[0x6e; 32]).public();
        let peer = SecretKey::from_bytes(&[0x6d; 32]).public();
        let (own, theirs) = (
            url("https://own.example.org"),
            url("https://peer-chosen.example.org"),
        );
        let stored = custom(&[own.as_str()]);
        let private = || install(local, Some(RelayMap::from_iter([own.clone()])), &stored);
        let route = EndpointAddr::new(peer).with_relay_url(theirs.clone());
        for (privacy_first, privacy_closes_first) in
            [(true, true), (true, false), (false, true), (false, false)]
        {
            let (privacy, other) = if privacy_first {
                let privacy = private();
                (privacy, install(local, None, &stored))
            } else {
                let other = install(local, None, &stored);
                (private(), other)
            };
            assert!(is_trusted(local, &own));
            assert!(!is_trusted(local, &theirs));
            assert!(names_only_untrusted_relays(local, &route));
            if privacy_closes_first {
                drop(privacy);
                assert!(
                    is_trusted(local, &theirs),
                    "the other bind trusts every relay"
                );
                drop(other);
            } else {
                drop(other);
                assert!(
                    !is_trusted(local, &theirs),
                    "the privacy bind keeps its policy"
                );
                assert!(is_trusted(local, &own));
                drop(privacy);
            }
            assert!(!is_trusted(local, &own), "no policy once both binds closed");
        }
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
        let _policy = install(local, Some(RelayMap::from_iter([own.clone()])), &stored);
        assert!(!is_trusted(local, &pinned));

        trust_relay_choice(local, &stored.with_space_relays([pinned.clone()]));
        assert!(is_trusted(local, &pinned));
        assert!(is_trusted(local, &own));

        trust_relay_choice(local, &stored);
        assert!(!is_trusted(local, &pinned));
    }

    /// A relay the account's own other device names is trusted, until the app hands a
    /// set without it; a new bind starts with none, and keeps none once the older closed.
    #[test]
    fn the_own_devices_relays_are_trusted_as_the_app_names_them() {
        let local = SecretKey::from_bytes(&[0x77; 32]).public();
        let (own, sibling) = (
            url("https://own.example.org"),
            url("https://laptop-relay.example.org"),
        );
        let stored = custom(&[own.as_str()]);
        let bind = || install(local, Some(RelayMap::from_iter([own.clone()])), &stored);
        let older = bind();
        assert!(!is_trusted(local, &sibling));
        trust_own_device_relays(local, [sibling.clone()]);
        assert!(is_trusted(local, &sibling));
        // A relay choice change keeps them.
        trust_relay_choice(local, &stored);
        assert!(is_trusted(local, &sibling));
        trust_own_device_relays(local, []);
        assert!(!is_trusted(local, &sibling));
        trust_own_device_relays(local, [sibling.clone()]);
        let _newer = bind();
        assert!(!is_trusted(local, &sibling));
        drop(older);
        assert!(!is_trusted(local, &sibling));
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
        let _policy = install(
            local,
            Some(RelayMap::from_iter([own.clone()])),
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
    }

    /// The close of a bind removes its policy alone: never a newer bind's of the same id,
    /// nor an older one's.
    #[test]
    fn a_closed_bind_forgets_only_its_own_policy() {
        let local = SecretKey::from_bytes(&[0x7c; 32]).public();
        let (own, theirs) = (
            url("https://own.example.org"),
            url("https://theirs.example.org"),
        );
        let stored = custom(&[own.as_str()]);
        let bind = || install(local, Some(RelayMap::from_iter([own.clone()])), &stored);
        for older_closes_first in [true, false] {
            let (older, newer) = (bind(), bind());
            let (first, second) = if older_closes_first {
                (older, newer)
            } else {
                (newer, older)
            };
            drop(first);
            assert!(is_trusted(local, &own), "the other bind keeps its policy");
            assert!(!is_trusted(local, &theirs));
            drop(second);
            assert!(!is_trusted(local, &own), "no policy once both binds closed");
        }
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
        // Without a running bind every relay is untrusted.
        assert!(names_only_untrusted_relays(local, &mixed));

        let _policy = install(
            local,
            Some(RelayMap::from_iter([own.clone()])),
            &custom(&[own.as_str()]),
        );
        assert!(names_only_untrusted_relays(local, &foreign));
        assert!(!names_only_untrusted_relays(local, &mixed));
        assert!(!names_only_untrusted_relays(local, &bare));
    }
}
