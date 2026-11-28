//! Custom relays with automatic fallback (plan slice N1, ADR 0055 decision
//! 60).
//!
//! A device uses either the build's default relays or one to three relays its
//! user runs ([`RelayChoice`]). The choice replaces the relay transport:
//! address lookup on the operator's pkarr relay ([`BUNDLED_PKARR_RELAY_URLS`])
//! stays, a server link's own pkarr relay ([`CustomRelays::with_pkarr`]) is
//! published to and resolved from beside it, and iroh dials a peer's home
//! relay whether or not that relay is in this device's own relay map, so
//! devices on different relays still reach each other. Privacy mode is the
//! exception: there a device sends only through relays its user chose
//! ([`trusted`], R7-4).
//!
//! With custom relays, [`spawn_relay_fallback`] follows the endpoint's home
//! relay: while no custom relay is connected, the default relays take the
//! custom ones' place in the endpoint's relay map, and the custom relays come
//! back once one answers a probe (see the `fallback` module doc for the
//! rules). Every phase is reported as a [`RelayRouteStatus`] through a
//! [`RelayStatusPublisher`], numbered so a reader keeps the newest.
//! [`probe_relay`] checks one relay from a throwaway endpoint.
//!
//! The account runtime's endpoint takes the choice with the fallback above.
//! The short, attended endpoints of pairing (joiner and approver) and of a
//! recovering device bind no fallback task, so they take the choice with the
//! default relays added ([`RelayChoice::with_default_relays`]): a custom
//! relay that is down never leaves their code without a home relay.

mod fallback;
mod last_resort;
mod liveness;
pub(crate) mod trusted;
pub(crate) mod unreachable;

use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    sync::OnceLock,
    time::Duration,
};

use hub_core::limits::RELAY_URL_BYTES;
use iroh::{
    Endpoint, RelayMap, RelayMode, RelayUrl, SecretKey, Watcher,
    endpoint::{BindError, Builder, PortmapperConfig, presets},
};
use n0_future::{FuturesUnordered, StreamExt};
use tokio::{sync::watch, time::Instant};
use url::Url;

pub use fallback::{RelayFallbackTask, avoid_dead_custom_relays, spawn_relay_fallback};
pub use last_resort::{LastResortTask, LastResortTimings, avoid_dead_relays, spawn_last_resort};
pub use liveness::{RelayLivenessTask, RelayLivenessTimings, spawn_relay_liveness};
pub use trusted::{
    AttemptRelayTrust, close_untrusted_relay_paths, is_chosen_relay, names_only_untrusted_relays,
    trust_own_device_relays, trust_relay_choice, trust_relays_for_attempt,
};

/// The most custom relays one device names.
pub const MAX_CUSTOM_RELAYS: usize = 3;
/// The bounded union of joined Spaces, ordered by the account's persisted join order.
pub const MAX_SPACE_RELAYS: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceRelays(Vec<RelayUrl>);

/// The longest entry parsed at all; its canonical URL must then fit
/// [`RELAY_URL_BYTES`].
const MAX_RELAY_URL_INPUT_BYTES: usize = 4 * RELAY_URL_BYTES;

/// One to [`MAX_CUSTOM_RELAYS`] distinct relay URLs a user runs, each checked
/// by [`CustomRelays::parse`], and the pkarr relay of the server they came
/// with, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomRelays {
    urls: Vec<RelayUrl>,
    /// A second pkarr relay the endpoint publishes its address record to and
    /// looks peers up on, beside the bundled ones.
    pkarr: Option<Url>,
}

impl CustomRelays {
    /// Parses user text, one entry per relay. Each entry is trimmed and must
    /// be an `https` URL, or `http` for `localhost` or a loopback address
    /// (a local `iroh-relay --dev`), with a host, an optional port, no user
    /// info, query or fragment, and an empty or `/` path; its canonical form
    /// must fit [`RELAY_URL_BYTES`] and differ from every earlier entry's.
    pub fn parse<S: AsRef<str>>(entries: &[S]) -> Result<Self, CustomRelaysError> {
        if entries.is_empty() {
            return Err(CustomRelaysError::Empty);
        }
        if entries.len() > MAX_CUSTOM_RELAYS {
            return Err(CustomRelaysError::TooMany);
        }
        let mut urls = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            let url = parse_relay_url(entry.as_ref(), index)?;
            if urls.contains(&url) {
                return Err(CustomRelaysError::Duplicate { index });
            }
            urls.push(url);
        }
        Ok(Self { urls, pkarr: None })
    }

    /// These relays with `pkarr`, the pkarr relay of the server they came
    /// with (a server link's `pkarr`), as a second publisher and resolver.
    #[must_use]
    pub fn with_pkarr(mut self, pkarr: Option<Url>) -> Self {
        self.pkarr = pkarr;
        self
    }

    /// The pkarr relay these relays came with, if any.
    #[must_use]
    pub const fn pkarr(&self) -> Option<&Url> {
        self.pkarr.as_ref()
    }

    /// The relays in the order the user gave them, canonical.
    #[must_use]
    pub fn urls(&self) -> &[RelayUrl] {
        &self.urls
    }

    #[must_use]
    pub fn contains(&self, url: &RelayUrl) -> bool {
        self.urls.contains(url)
    }

    /// The relays with the configs an endpoint bound on them uses: the
    /// default QUIC address discovery port for each.
    pub(crate) fn relay_map(&self) -> RelayMap {
        self.urls.iter().cloned().collect()
    }
}

fn parse_relay_url(entry: &str, index: usize) -> Result<RelayUrl, CustomRelaysError> {
    let text = entry.trim();
    if text.len() > MAX_RELAY_URL_INPUT_BYTES {
        return Err(CustomRelaysError::TooLong { index });
    }
    let url = text
        .parse::<RelayUrl>()
        .map_err(|_| CustomRelaysError::Invalid { index })?;
    match url.scheme() {
        "https" => {}
        "http" if is_loopback_host(&url) => {}
        _ => return Err(CustomRelaysError::Scheme { index }),
    }
    let malformed = url.host_str().is_none_or(str::is_empty)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/";
    if malformed {
        return Err(CustomRelaysError::Invalid { index });
    }
    if url.as_str().len() > RELAY_URL_BYTES {
        return Err(CustomRelaysError::TooLong { index });
    }
    Ok(url)
}

/// `localhost`, or an IPv4 or IPv6 loopback address.
fn is_loopback_host(url: &RelayUrl) -> bool {
    match url.host_str() {
        Some("localhost") => true,
        Some(host) => host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback()),
        None => false,
    }
}

/// Why [`CustomRelays::parse`] refused a list; `index` names the entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CustomRelaysError {
    #[error("at least one relay URL is required")]
    Empty,
    #[error("at most {MAX_CUSTOM_RELAYS} relay URLs are allowed")]
    TooMany,
    #[error("relay URL {index} is not a relay address")]
    Invalid { index: usize },
    #[error("relay URL {index} must use https, or http on this computer only")]
    Scheme { index: usize },
    #[error("relay URL {index} is longer than {RELAY_URL_BYTES} bytes")]
    TooLong { index: usize },
    #[error("relay URL {index} repeats an earlier one")]
    Duplicate { index: usize },
}

impl CustomRelaysError {
    /// The refused entry's position, for an error about one entry.
    #[must_use]
    pub const fn index(self) -> Option<usize> {
        match self {
            Self::Empty | Self::TooMany => None,
            Self::Invalid { index }
            | Self::Scheme { index }
            | Self::TooLong { index }
            | Self::Duplicate { index } => Some(index),
        }
    }
}

/// Which relays a device's account endpoint uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RelayChoice {
    /// The build's default relays ([`default_relay_map`]).
    #[default]
    Default,
    /// The user's own relays, with the default ones as a fallback.
    Custom(CustomRelays),
    /// Account preference first, then signed pins of joined Spaces, then ours.
    Space {
        custom: Option<CustomRelays>,
        pinned: SpaceRelays,
    },
}

impl RelayChoice {
    /// The choice for an endpoint that binds no fallback task (pairing and
    /// recovery): custom relays with the default relays after them, so a
    /// custom relay that is down still leaves a home relay; the default
    /// choice as it is. The pkarr relay stays.
    #[must_use]
    pub fn with_default_relays(&self) -> Self {
        self.with_relays_after(&default_relay_map().urls::<Vec<RelayUrl>>())
    }

    /// [`Self::with_default_relays`] with `defaults` in the bundled relays'
    /// place.
    #[must_use]
    pub fn with_relays_after(&self, defaults: &[RelayUrl]) -> Self {
        if matches!(self, Self::Default) {
            return Self::Default;
        }
        let mut urls = self.preferred_urls();
        for url in defaults {
            if !urls.contains(url) {
                urls.push(url.clone());
            }
        }
        Self::Custom(CustomRelays {
            urls,
            pkarr: self.pkarr().cloned(),
        })
    }

    /// The user's stored choice, without the derived Space tier.
    #[must_use]
    pub fn configured(&self) -> Self {
        match self {
            Self::Space { custom, .. } => custom.clone().map_or(Self::Default, Self::Custom),
            _ => self.clone(),
        }
    }

    /// Bounded, first-wins Space pins; the caller validates signed records before selecting them.
    #[must_use]
    pub fn with_space_relays(&self, urls: impl IntoIterator<Item = RelayUrl>) -> Self {
        let custom = match self.configured() {
            Self::Custom(custom) => Some(custom),
            _ => None,
        };
        let mut pinned = Vec::new();
        for url in urls {
            if custom.as_ref().is_some_and(|own| own.contains(&url)) || pinned.contains(&url) {
                continue;
            }
            pinned.push(url);
            if pinned.len() == MAX_SPACE_RELAYS {
                break;
            }
        }
        if pinned.is_empty() {
            return custom.map_or(Self::Default, Self::Custom);
        }
        Self::Space {
            custom,
            pinned: SpaceRelays(pinned),
        }
    }

    #[must_use]
    pub fn space_urls(&self) -> &[RelayUrl] {
        match self {
            Self::Space { pinned, .. } => &pinned.0,
            _ => &[],
        }
    }

    /// All preferred URLs, in tier order, for last-resort and dead-address accounting.
    #[must_use]
    pub fn preferred_urls(&self) -> Vec<RelayUrl> {
        let mut urls = self.primary().map_or_else(Vec::new, |primary| primary.urls);
        for url in self.space_urls() {
            if !urls.contains(url) {
                urls.push(url.clone());
            }
        }
        urls
    }

    pub(crate) fn primary(&self) -> Option<CustomRelays> {
        match self {
            Self::Default => None,
            Self::Custom(custom)
            | Self::Space {
                custom: Some(custom),
                ..
            } => Some(custom.clone()),
            Self::Space {
                custom: None,
                pinned,
            } => {
                // A pin adds a tier; it never replaces the bundled relays as the only one.
                let mut urls = default_relay_map().urls::<Vec<RelayUrl>>();
                for url in &pinned.0 {
                    if !urls.contains(url) {
                        urls.push(url.clone());
                    }
                }
                Some(CustomRelays { urls, pkarr: None })
            }
        }
    }

    /// The pkarr relay this choice adds beside the bundled ones.
    #[must_use]
    pub fn pkarr(&self) -> Option<&Url> {
        match self {
            Self::Default => None,
            Self::Custom(custom) => custom.pkarr(),
            Self::Space { custom, .. } => custom.as_ref().and_then(CustomRelays::pkarr),
        }
    }

    /// The relay mode an endpoint binds with: the build's default relays
    /// ([`default_relay_map`]) or the user's own.
    pub(crate) fn relay_mode(&self) -> Option<RelayMode> {
        match self {
            Self::Default => Some(RelayMode::Custom(default_relay_map())),
            Self::Custom(custom) => Some(RelayMode::Custom(custom.relay_map())),
            Self::Space { .. } => self
                .primary()
                .map(|primary| RelayMode::Custom(primary.relay_map())),
        }
    }
}

/// The operator's relays the build ships with (plan milestone M15): the
/// project's own `iroh-relay` 1.3.0 on its regional nodes, named
/// `<region>-<n>.relay.yappers.io` (`deploy/selfhost/relay-node.sh`), Europe
/// first. Each serves HTTPS on 443 and QUIC address discovery on the default
/// port. iroh homes a device on the one with the lowest recent latency.
pub const BUNDLED_RELAY_URLS: &[&str] = &[
    "https://eu-1.relay.yappers.io",
    "https://us-1.relay.yappers.io",
];

/// The operator's pkarr relays the build ships with: the project's own
/// `iroh-dns-server` 1.3.0 on each regional node, serving pkarr over HTTPS on
/// port 8443 behind nginx, and the only ones the build uses. Every public
/// endpoint publishes its address record to each and looks peers up on all
/// of them at once (`crate::endpoint`), and short codes are written to each
/// and read from all (`crate::short_code_registry`). Each keeps a record for
/// 30 days and limits writes per IP address (1 a second, a burst of 60).
/// Each URL ends without a slash: iroh's client appends the record key as
/// one more path segment.
pub const BUNDLED_PKARR_RELAY_URLS: &[&str] = &[
    "https://eu-1.relay.yappers.io:8443/pkarr",
    "https://us-1.relay.yappers.io:8443/pkarr",
];

/// [`BUNDLED_PKARR_RELAY_URLS`], parsed, the most preferred first: the pkarr
/// relays every public endpoint and every short-code registry uses. Only a
/// build with the test-only `swarm-hooks` feature can put others in their
/// place (`crate::swarm_hooks::set_pkarr_relays`).
#[must_use]
pub fn bundled_pkarr_relays() -> Vec<Url> {
    #[cfg(feature = "swarm-hooks")]
    if let Some(relays) = crate::swarm_hooks::pkarr_relays() {
        return relays;
    }
    BUNDLED_PKARR_RELAY_URLS
        .iter()
        .map(|url| Url::parse(url).expect("a bundled pkarr relay URL is a valid URL"))
        .collect()
}

/// The relays of last resort (Wave R3): n0's public relays ([`n0_relay_map`]).
/// n0 offers them for development, so they come in only while none of our
/// relays, nor any custom one, connects (`last_resort`), and leave as soon as
/// one of ours answers again; never in privacy mode ([`last_resort_allowed`]).
/// A build with the test-only `swarm-hooks` feature can name others
/// (`crate::swarm_hooks`).
#[must_use]
pub fn last_resort_relay_map() -> RelayMap {
    #[cfg(feature = "swarm-hooks")]
    if let Some(urls) = crate::swarm_hooks::last_resort_relays() {
        return urls.into_iter().collect();
    }
    n0_relay_map()
}

/// n0's public relays, which iroh names: the last resort outside privacy mode.
pub(crate) fn n0_relay_map() -> RelayMap {
    iroh::defaults::prod::default_relay_map()
}

/// Whether `relay` is one of n0's: its host is one that iroh's n0 relay maps name
/// (production and staging), whatever its case, trailing dot, port or path. An IP literal
/// never is: only DNS could tell which addresses are n0's.
pub(crate) fn is_n0_relay(relay: &RelayUrl) -> bool {
    static HOSTS: OnceLock<BTreeSet<String>> = OnceLock::new();
    let hosts = HOSTS.get_or_init(|| {
        n0_relay_map()
            .urls::<Vec<RelayUrl>>()
            .into_iter()
            .chain(iroh::defaults::staging::default_relay_map().urls::<Vec<_>>())
            .filter_map(|url| relay_domain(&url))
            .collect()
    });
    relay_domain(relay).is_some_and(|domain| hosts.contains(&domain))
}

/// `relay`'s domain, lowercase and without a trailing dot; none for an IP literal.
fn relay_domain(relay: &RelayUrl) -> Option<String> {
    match relay.host()? {
        url::Host::Domain(domain) => Some(domain.trim_end_matches('.').to_ascii_lowercase()),
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => None,
    }
}

/// Whether an endpoint bound in `mode` may take the relays of last resort: the public mode
/// only. Privacy mode never uses n0's relays, not even as the last resort (R7-4, owner
/// decision 2026-10-30): with none of its own relays reachable it stays unreachable, and
/// the local mode uses no relay. A `swarm-hooks` build whose run names its own stand-in
/// (`crate::swarm_hooks`) takes it in privacy mode as well: its relay-only bots stand in for
/// devices on separate networks, and the stand-in is the run's own loopback relay.
#[must_use]
pub fn last_resort_allowed(mode: crate::EndpointMode) -> bool {
    #[cfg(feature = "swarm-hooks")]
    if mode == crate::EndpointMode::RelayOnly && crate::swarm_hooks::last_resort_relays().is_some()
    {
        return true;
    }
    mode == crate::EndpointMode::Public
}

/// The build's default relays: the bundled operator relays
/// ([`BUNDLED_RELAY_URLS`]) and no others. iroh picks the home relay by
/// latency and dials a peer's home relay whether or not it is listed, so a
/// device still reaches a peer on its own relays. The one place that
/// defines them.
#[must_use]
pub fn default_relay_map() -> RelayMap {
    #[cfg(feature = "swarm-hooks")]
    if let Some(urls) = crate::swarm_hooks::default_relays() {
        return urls.into_iter().collect();
    }
    BUNDLED_RELAY_URLS
        .iter()
        .map(|url| {
            url.parse::<RelayUrl>()
                .expect("a bundled relay URL is a valid relay URL")
        })
        .collect()
}

/// What the account endpoint's relays are doing, for the settings and the
/// fallback notices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RelayRouteStatus {
    /// No public network runs.
    #[default]
    Off,
    /// The default relays are the choice.
    Default,
    /// Waiting for a custom relay to become the connected home relay.
    CustomConnecting,
    /// A custom relay is the connected home relay.
    Custom { home: RelayUrl },
    /// Waiting for the selected Space relay tier.
    SpaceConnecting,
    /// A relay pinned by a joined Space is connected.
    Space { home: RelayUrl },
    /// No custom relay answered for the grace: the default relays took their
    /// place and no default relay is connected yet, or a probe decides
    /// whether the custom relays are really down.
    FallbackConnecting,
    /// The custom relays are down; `home` is the connected home relay, or
    /// the last one while none is.
    FallenBack { home: RelayUrl },
}

/// One published [`RelayRouteStatus`]: `seq` grows with every change a
/// publisher makes, so a reader that gets statuses over several paths keeps
/// the one with the highest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelayStatusUpdate {
    pub seq: u64,
    /// The relay choice of the runtime that published the status, so a
    /// reader never charges an old runtime's status to a newer choice.
    pub choice: RelayChoice,
    pub status: RelayRouteStatus,
    /// Whether n0's public relays stand in for ours and the custom ones,
    /// none of which connects (Wave R3, `last_resort`).
    pub last_resort: bool,
}

/// A cheap handle on the one relay status of a process, which lives across
/// network restarts. It starts at `Off` with `seq` 0.
#[derive(Clone, Debug)]
pub struct RelayStatusPublisher {
    sender: watch::Sender<RelayStatusUpdate>,
}

impl Default for RelayStatusPublisher {
    fn default() -> Self {
        Self {
            sender: watch::Sender::new(RelayStatusUpdate::default()),
        }
    }
}

impl RelayStatusPublisher {
    /// Makes `status`, published by a runtime on the `choice` relays,
    /// current under the next `seq`; `false`, with nothing sent, when both
    /// already were.
    pub fn publish(&self, choice: &RelayChoice, status: RelayRouteStatus) -> bool {
        self.sender.send_if_modified(|current| {
            if current.status == status && current.choice == *choice {
                false
            } else {
                current.seq += 1;
                current.choice = choice.clone();
                // A network that stops leaves no last resort behind.
                if status == RelayRouteStatus::Off {
                    current.last_resort = false;
                }
                current.status = status;
                true
            }
        })
    }

    /// Whether the relays of last resort stand in now; `false`, with nothing
    /// sent, when that was already so.
    pub fn set_last_resort(&self, last_resort: bool) -> bool {
        self.sender.send_if_modified(|current| {
            if current.last_resort == last_resort {
                false
            } else {
                current.seq += 1;
                current.last_resort = last_resort;
                true
            }
        })
    }

    #[must_use]
    pub fn current(&self) -> RelayStatusUpdate {
        self.sender.borrow().clone()
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<RelayStatusUpdate> {
        self.sender.subscribe()
    }
}

/// What this device knows of one of its own relays' connections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayConnection {
    /// The endpoint is connected to the relay.
    Connected,
    /// The endpoint uses the relay and is not connected yet; no monitor has found it down.
    Connecting,
    /// A monitor found the relay down, or its last connection attempt failed.
    Unreachable,
}

/// One relay as this device reads it without a dial: `state` is set only for a relay the
/// device uses, and `latency` stays `None` until a source reports one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayReading {
    pub relay: RelayUrl,
    pub state: Option<RelayConnection>,
    pub latency: Option<Duration>,
}

impl RelayReading {
    /// A relay this device does not use: address only.
    #[must_use]
    pub const fn address_only(relay: RelayUrl) -> Self {
        Self {
            relay,
            state: None,
            latency: None,
        }
    }
}

/// Reads what `endpoint` already knows of `relays` under `choice`, never opening a
/// connection: an O(relays) pass over the cached home-relay statuses and the monitors' dead
/// sets. A relay the device uses (the bundled defaults or the choice) is `Connected` when
/// the endpoint reports a connection, `Unreachable` when its last attempt failed or a monitor
/// found it down, and `Connecting` otherwise; every other relay is address only (no state).
#[must_use]
pub fn read_relay_states(
    endpoint: &Endpoint,
    choice: &RelayChoice,
    relays: &[RelayUrl],
) -> Vec<RelayReading> {
    let home: BTreeMap<RelayUrl, (bool, bool)> = endpoint
        .home_relay_status()
        .get()
        .into_iter()
        .map(|status| {
            (
                status.url().clone(),
                (status.is_connected(), status.last_error().is_some()),
            )
        })
        .collect();
    let defaults = default_relay_map();
    let preferred = choice.preferred_urls();
    relays
        .iter()
        .map(|relay| {
            let mut reading = RelayReading::address_only(relay.clone());
            if !defaults.contains(relay) && !preferred.contains(relay) {
                return reading;
            }
            reading.state = Some(match home.get(relay) {
                Some((true, _)) => RelayConnection::Connected,
                Some((false, true)) => RelayConnection::Unreachable,
                _ if unreachable::is_dead(endpoint.id(), relay) => RelayConnection::Unreachable,
                _ => RelayConnection::Connecting,
            });
            reading
        })
        .collect()
}

/// The fallback monitor's timings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelayFallbackTimings {
    /// How long no custom relay may be the connected home relay before the
    /// default relays are added.
    pub grace: Duration,
    /// How long one probe of the custom relays waits for an answer.
    pub probe_timeout: Duration,
    /// The first wait between probes once the default relays took the
    /// custom ones' place.
    pub probe_initial: Duration,
    /// The longest wait between probes; each failed probe doubles the wait
    /// up to it.
    pub probe_max: Duration,
    /// How long a custom relay must stay connected before the wait between
    /// probes starts over at `probe_initial`.
    pub stable_reset: Duration,
}

impl Default for RelayFallbackTimings {
    fn default() -> Self {
        Self {
            grace: Duration::from_secs(20),
            probe_timeout: Duration::from_secs(10),
            probe_initial: Duration::from_secs(30),
            probe_max: Duration::from_secs(5 * 60),
            stable_reset: Duration::from_secs(10 * 60),
        }
    }
}

/// How the endpoints bound here verify relay certificates: always with the
/// platform's roots, except for the self-signed local relays tests run.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RelayTls {
    #[cfg(test)]
    insecure: bool,
}

impl RelayTls {
    /// The platform's roots, the only choice outside tests.
    pub(crate) const PLATFORM: Self = Self {
        #[cfg(test)]
        insecure: false,
    };

    #[cfg(test)]
    pub(crate) const fn insecure_for_tests() -> Self {
        Self { insecure: true }
    }

    pub(crate) fn apply(self, builder: Builder) -> Builder {
        #[cfg(test)]
        if self.insecure {
            return builder.ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify());
        }
        builder
    }
}

/// Checks that `url` answers: binds a throwaway endpoint with a fresh key
/// that publishes nothing and uses `url` alone, over no IP transport, and
/// waits until the relay is its connected home relay. Answers the time to
/// connect, bind and net report included, so never a bare round trip. The
/// endpoint is closed in the background on every path, a timeout and a
/// dropped call included.
pub async fn probe_relay(url: &RelayUrl, timeout: Duration) -> Result<Duration, RelayProbeError> {
    probe_relay_with(url.clone(), timeout, RelayTls::PLATFORM).await
}

/// Probes every relay in `urls` at once; `true` as soon as one answers.
pub(crate) async fn probe_any(urls: Vec<RelayUrl>, timeout: Duration, tls: RelayTls) -> bool {
    let mut probes = urls
        .into_iter()
        .map(|url| probe_relay_with(url, timeout, tls))
        .collect::<FuturesUnordered<_>>();
    while let Some(answer) = probes.next().await {
        if answer.is_ok() {
            return true;
        }
    }
    false
}

async fn probe_relay_with(
    url: RelayUrl,
    timeout: Duration,
    tls: RelayTls,
) -> Result<Duration, RelayProbeError> {
    let started = Instant::now();
    let deadline = started + timeout;
    let builder = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::generate())
        .relay_mode(RelayMode::custom([url]))
        .clear_ip_transports()
        .portmapper_config(PortmapperConfig::Disabled);
    let endpoint = match tokio::time::timeout_at(deadline, tls.apply(builder).bind()).await {
        Ok(bound) => ProbeEndpoint::new(bound.map_err(RelayProbeError::Bind)?),
        Err(_) => return Err(RelayProbeError::Unreachable { last_error: None }),
    };
    let probe = endpoint.get();
    match tokio::time::timeout_at(deadline, probe.online()).await {
        Ok(()) => Ok(started.elapsed()),
        Err(_) => Err(RelayProbeError::Unreachable {
            last_error: probe
                .home_relay_status()
                .get()
                .iter()
                .find_map(|status| status.last_error().map(ToString::to_string)),
        }),
    }
}

/// Closes a probe endpoint when dropped, without waiting for the close.
pub(crate) struct ProbeEndpoint(Endpoint);

impl ProbeEndpoint {
    pub(crate) fn new(endpoint: Endpoint) -> Self {
        Self(endpoint)
    }

    pub(crate) fn get(&self) -> &Endpoint {
        &self.0
    }
}

impl Drop for ProbeEndpoint {
    fn drop(&mut self) {
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let endpoint = self.0.clone();
            runtime.spawn(async move { endpoint.close().await });
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RelayProbeError {
    /// The relay did not become the probe's connected home relay in time.
    /// `last_error` is the relay connection's last error, for logs only.
    #[error(
        "the relay did not answer in time: {}",
        .last_error.as_deref().unwrap_or("no connection error was reported")
    )]
    Unreachable { last_error: Option<String> },
    #[error("the probe endpoint could not bind: {0}")]
    Bind(#[source] BindError),
}

#[cfg(test)]
mod tests;
