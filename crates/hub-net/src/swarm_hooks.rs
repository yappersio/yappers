//! Test-only network faults for the bot swarm's fault schedule
//! (`apps/yappers-swarm`, audit assurance item AS-2), compiled only with the
//! `swarm-hooks` feature, which no shipped build enables. Every switch is
//! process-wide (one bot is one process) and off until the swarm turns it
//! on, so a build with the feature behaves as one without until then.
//!
//! - A deny set of remote endpoint ids ([`DenyHook`], installed on every
//!   endpoint [`crate::endpoint::EndpointConfig::bind`] binds): a dial to
//!   one is refused before any packet is sent, a connection with one,
//!   either direction, is closed once its handshake names the peer, and the
//!   connections already open with one when the set changes are closed.
//!   Both sides of a partition set the other side's endpoints, so neither
//!   reaches the other by any path, relays included.
//! - Duplicated sends: every friend packet this process sends successfully
//!   is sent once more on a fresh exchange
//!   (`protocols::friend_packet::FriendPacketClient::send`), and hub-app
//!   writes every gossip and ops frame twice; the receivers must show each
//!   item once.
//! - A delay before every such send.
//! - The pkarr relays every endpoint looks addresses up on and every
//!   short-code registry writes to ([`crate::relays::bundled_pkarr_relays`]),
//!   in place of the operator's: the run's own loopback relay
//!   (`crate::local_pkarr`), so the bots, all behind this machine's one
//!   address, are not held to the operator's relay's limit on writes from
//!   one address. A bot takes them from [`PKARR_RELAYS_ENV`], the
//!   orchestrator from [`set_pkarr_relays`].
//! - No local network for privacy mode ([`set_private_lan_off`]): a
//!   `RelayOnly` endpoint bound while it is on binds no private interface
//!   socket, as on a device whose peers are all on other networks. Every bot
//!   runs on one machine, so without it two privacy-mode bots always find
//!   each other's LAN path (owner decision 2026-11-13) and a probe of the
//!   relay route could never see one.
//! - A path mode for cross-machine runs ([`PathMode`], [`PATH_MODE_ENV`]): `relay` binds every
//!   public endpoint as a relay-only one with no local-network socket, so every byte goes
//!   through a relay; `direct` binds no relay and adds none later (last resort, fallback), so
//!   every byte goes direct. `default` is the product's behaviour.
//! - A path ledger ([`path_ledger`]): every connection a bound endpoint accepts or opens, with
//!   the path its handshake selected and, sampled by [`sample_paths`], the bytes each of its
//!   paths carried, by class (direct on the local network, direct over the internet, or a
//!   relay host), so a run proves which way its bytes went.
//! - An impairment profile for the intensive run ([`impair`]): latency,
//!   jitter, loss bursts and a datagram bandwidth cap at the hub's send
//!   points.

mod impair;
pub use impair::{
    DatagramFate, ImpairCounters, Impairment, datagram_fate, impair_counters, impair_reliable,
    impairment, reliable_wait, set_impairment,
};

use std::{
    collections::BTreeSet,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use url::Url;

use iroh::{
    EndpointAddr, EndpointId,
    endpoint::{
        AfterHandshakeOutcome, BeforeConnectOutcome, Connection, EndpointHooks, VarInt,
        WeakConnectionHandle,
    },
};

/// The close code of a connection the deny set refuses: no ALPN refusal, so
/// the peer records nothing about the protocol.
const PARTITION_CLOSE: u32 = 0x5717;

static DENIED: Mutex<BTreeSet<[u8; 32]>> = Mutex::new(BTreeSet::new());
/// Every connection the hook accepted, by remote endpoint, so a partition
/// can cut the ones open before it (weak: they close when the app drops
/// them, as without the hook).
static LIVE: Mutex<Vec<([u8; 32], WeakConnectionHandle)>> = Mutex::new(Vec::new());
static DUPLICATE_SENDS: AtomicBool = AtomicBool::new(false);
static PRIVATE_LAN_OFF: AtomicBool = AtomicBool::new(false);
static DELAY_MS: AtomicU64 = AtomicU64::new(0);
static REFUSED_DIALS: AtomicU64 = AtomicU64::new(0);
static REFUSED_CONNECTIONS: AtomicU64 = AtomicU64::new(0);
static DUPLICATED: AtomicU64 = AtomicU64::new(0);
static DELAYED: AtomicU64 = AtomicU64::new(0);
static PKARR_RELAYS: Mutex<Option<Vec<Url>>> = Mutex::new(None);
/// Test-only attachment download pacing: one delay per `step_bytes` received.
static ATTACHMENT_THROTTLE_STEP_BYTES: AtomicU64 = AtomicU64::new(0);
static ATTACHMENT_THROTTLE_DELAY_MS: AtomicU64 = AtomicU64::new(0);

/// Test-only: slow every Space or DM blob download by `delay_ms` per
/// `step_bytes` received, so a probe can act while a 64 MiB file is in
/// flight. `step_bytes` zero turns it off.
pub fn set_attachment_throttle(step_bytes: u64, delay_ms: u64) {
    ATTACHMENT_THROTTLE_STEP_BYTES.store(step_bytes, Ordering::Release);
    ATTACHMENT_THROTTLE_DELAY_MS.store(delay_ms, Ordering::Release);
}

/// Test-only: with `off`, every privacy-mode endpoint bound from now on binds no
/// private interface socket (see the module doc); `false` restores the LAN path
/// for later binds.
pub fn set_private_lan_off(off: bool) {
    PRIVATE_LAN_OFF.store(off, Ordering::Release);
}

/// Whether privacy-mode binds skip the local network now.
#[must_use]
pub fn private_lan_off() -> bool {
    PRIVATE_LAN_OFF.load(Ordering::Acquire)
}

/// The configured `(step_bytes, delay)` when a download should be paced.
#[must_use]
pub fn attachment_throttle() -> Option<(u64, u64)> {
    let step = ATTACHMENT_THROTTLE_STEP_BYTES.load(Ordering::Acquire);
    let delay = ATTACHMENT_THROTTLE_DELAY_MS.load(Ordering::Acquire);
    (step > 0 && delay > 0).then_some((step, delay))
}

/// The environment variable a bot's pkarr relays come from: their URLs,
/// separated by commas, in place of the bundled ones.
pub const PKARR_RELAYS_ENV: &str = "HUB_SWARM_PKARR_RELAYS";

/// The environment variable a bot's default relays come from (the
/// "infra-off" run, Wave R4): their URLs, separated by commas, in place of
/// the bundled ones.
pub const DEFAULT_RELAYS_ENV: &str = "HUB_SWARM_DEFAULT_RELAYS";

/// The environment variable a bot's relays of last resort come from, in
/// place of n0's (Wave R3, R4).
pub const LAST_RESORT_RELAYS_ENV: &str = "HUB_SWARM_LAST_RESORT_RELAYS";

/// The environment variable the DHT nodes a bot bootstraps from come from
/// (the run's own local DHT, Wave R4): `ip:port`, separated by commas.
pub const DHT_BOOTSTRAP_ENV: &str = "HUB_SWARM_DHT_BOOTSTRAP";

/// The DHT bootstrap nodes [`DHT_BOOTSTRAP_ENV`] names, if any.
pub(crate) fn dht_bootstrap() -> Option<Vec<String>> {
    if let Some(nodes) = DHT_BOOTSTRAP_OVERRIDE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        return Some(nodes.clone());
    }
    let value = std::env::var(DHT_BOOTSTRAP_ENV).ok()?;
    let nodes: Vec<String> = value
        .split(',')
        .map(str::trim)
        .filter(|node| !node.is_empty())
        .map(str::to_owned)
        .collect();
    (!nodes.is_empty()).then_some(nodes)
}

/// The relays `variable` names, comma-separated; `None` when it is unset or
/// empty. A URL that does not parse stops the process, as for the pkarr
/// relays.
fn relays_from_env(variable: &str) -> Option<Vec<iroh::RelayUrl>> {
    let value = std::env::var(variable).ok()?;
    let relays: Vec<iroh::RelayUrl> = value
        .split(',')
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(|url| {
            url.parse()
                .unwrap_or_else(|_| panic!("{variable} names an invalid relay URL: {url}"))
        })
        .collect();
    (!relays.is_empty()).then_some(relays)
}

/// The default relays [`DEFAULT_RELAYS_ENV`] names, if any.
pub(crate) fn default_relays() -> Option<Vec<iroh::RelayUrl>> {
    relays_from_env(DEFAULT_RELAYS_ENV)
}

/// The relays of last resort [`LAST_RESORT_RELAYS_ENV`] names, if any.
pub(crate) fn last_resort_relays() -> Option<Vec<iroh::RelayUrl>> {
    relays_from_env(LAST_RESORT_RELAYS_ENV)
}

/// What the switches did so far in this process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetworkFaultCounters {
    pub refused_dials: u64,
    pub refused_connections: u64,
    pub duplicated_sends: u64,
    pub delayed_sends: u64,
}

/// Replaces the deny set with `endpoints` and closes the open connections
/// with them; empty heals the partition.
pub fn set_denied(endpoints: impl IntoIterator<Item = [u8; 32]>) {
    let denied: BTreeSet<[u8; 32]> = endpoints.into_iter().collect();
    *DENIED.lock().unwrap_or_else(PoisonError::into_inner) = denied.clone();
    let live = std::mem::take(&mut *LIVE.lock().unwrap_or_else(PoisonError::into_inner));
    let mut kept = Vec::with_capacity(live.len());
    for (id, handle) in live {
        let Some(connection) = handle.upgrade() else {
            continue;
        };
        if denied.contains(&id) {
            REFUSED_CONNECTIONS.fetch_add(1, Ordering::AcqRel);
            connection.close(VarInt::from_u32(PARTITION_CLOSE), b"swarm partition");
        } else {
            kept.push((id, handle));
        }
    }
    LIVE.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(kept);
}

/// Keeps a weak handle on an accepted connection; drops the closed ones
/// now and then so the list stays the size of the open connections.
fn remember(connection: &Connection) {
    let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if live.len() >= 256 {
        live.retain(|(_, handle)| handle.upgrade().is_some());
    }
    live.push((*connection.remote_id().as_bytes(), connection.weak_handle()));
}

/// Turns duplicated sends on or off, and sets the delay before each send.
pub fn set_send_faults(duplicate: bool, delay_ms: u64) {
    DUPLICATE_SENDS.store(duplicate, Ordering::Release);
    DELAY_MS.store(delay_ms, Ordering::Release);
}

/// Makes `relays` this process's pkarr relays, in place of the bundled ones
/// and of [`PKARR_RELAYS_ENV`], for every endpoint bound and every
/// short-code registry made from now on.
pub fn set_pkarr_relays(relays: Vec<Url>) {
    *PKARR_RELAYS.lock().unwrap_or_else(PoisonError::into_inner) = Some(relays);
}

/// The pkarr relays set for this process, by [`set_pkarr_relays`] or else
/// [`PKARR_RELAYS_ENV`]; `None` keeps the bundled ones. A variable that
/// names an invalid URL stops the process: a bot quietly on the operator's
/// relay would be the very thing the variable is there to prevent.
pub(crate) fn pkarr_relays() -> Option<Vec<Url>> {
    if let Some(relays) = PKARR_RELAYS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
    {
        return Some(relays);
    }
    let value = std::env::var(PKARR_RELAYS_ENV).ok()?;
    let relays: Vec<Url> = value
        .split(',')
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(|url| {
            url.parse()
                .unwrap_or_else(|_| panic!("{PKARR_RELAYS_ENV} names an invalid URL: {url}"))
        })
        .collect();
    (!relays.is_empty()).then_some(relays)
}

#[must_use]
pub fn counters() -> NetworkFaultCounters {
    NetworkFaultCounters {
        refused_dials: REFUSED_DIALS.load(Ordering::Acquire),
        refused_connections: REFUSED_CONNECTIONS.load(Ordering::Acquire),
        duplicated_sends: DUPLICATED.load(Ordering::Acquire),
        delayed_sends: DELAYED.load(Ordering::Acquire),
    }
}

fn denied(id: EndpointId) -> bool {
    DENIED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(id.as_bytes())
}

/// Whether each successful send goes out a second time; counts it.
pub fn duplicate_this_send() -> bool {
    let duplicate = DUPLICATE_SENDS.load(Ordering::Acquire);
    if duplicate {
        DUPLICATED.fetch_add(1, Ordering::AcqRel);
    }
    duplicate
}

/// Waits the configured delay before a send, if any.
pub async fn delay_send() {
    let delay = DELAY_MS.load(Ordering::Acquire);
    if delay > 0 {
        DELAYED.fetch_add(1, Ordering::AcqRel);
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    impair_reliable().await;
}

/// Refuses dials to, and connections with, a denied endpoint.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DenyHook;

impl EndpointHooks for DenyHook {
    async fn before_connect<'a>(
        &'a self,
        remote_addr: &'a EndpointAddr,
        _alpn: &'a [u8],
    ) -> BeforeConnectOutcome {
        if denied(remote_addr.id) {
            REFUSED_DIALS.fetch_add(1, Ordering::AcqRel);
            BeforeConnectOutcome::Reject
        } else {
            BeforeConnectOutcome::Accept
        }
    }

    async fn after_handshake<'a>(&'a self, connection: &'a Connection) -> AfterHandshakeOutcome {
        if denied(connection.remote_id()) {
            REFUSED_CONNECTIONS.fetch_add(1, Ordering::AcqRel);
            AfterHandshakeOutcome::Reject {
                error_code: VarInt::from_u32(PARTITION_CLOSE),
                reason: b"swarm partition".to_vec(),
            }
        } else {
            remember(connection);
            note_path_connection(connection);
            AfterHandshakeOutcome::Accept
        }
    }
}

/// The environment variable a bot's path mode comes from: `default`, `relay` or `direct`.
pub const PATH_MODE_ENV: &str = "HUB_SWARM_PATH_MODE";

/// Which paths this process's endpoints may use (see the module doc).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PathMode {
    #[default]
    Default,
    /// Relays only: no direct path is published, dialed or bound.
    Relay,
    /// Direct only: no relay is bound or added.
    Direct,
}

impl PathMode {
    /// The mode a name stands for; `None` for an unknown name.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "" | "default" => Some(Self::Default),
            "relay" => Some(Self::Relay),
            "direct" => Some(Self::Direct),
            _ => None,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Relay => "relay",
            Self::Direct => "direct",
        }
    }

    /// The mode an endpoint configured as `mode` binds as under this path mode: relay binds
    /// a public endpoint as a relay-only one, direct a relay-only one as a public one.
    #[must_use]
    pub const fn binds(self, mode: crate::EndpointMode) -> crate::EndpointMode {
        match (self, mode) {
            (Self::Relay, crate::EndpointMode::Public) => crate::EndpointMode::RelayOnly,
            (Self::Direct, crate::EndpointMode::RelayOnly) => crate::EndpointMode::Public,
            _ => mode,
        }
    }
}

static PATH_MODE: Mutex<PathMode> = Mutex::new(PathMode::Default);

/// Sets the path mode for every endpoint bound from now on (and every relay added later).
pub fn set_path_mode(mode: PathMode) {
    *PATH_MODE.lock().unwrap_or_else(PoisonError::into_inner) = mode;
}

/// The path mode now.
#[must_use]
pub fn path_mode() -> PathMode {
    *PATH_MODE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a relay may be added to an endpoint now (never in the direct path mode).
#[must_use]
pub fn relays_allowed() -> bool {
    path_mode() != PathMode::Direct
}

/// One path of one connection as the ledger keeps it.
#[derive(Clone, Debug, Default)]
struct LedgerPath {
    class: String,
    bytes: u64,
    selected: bool,
}

/// One connection in the ledger: its remote, its weak handle while it lives, and its paths
/// by remote address.
struct LedgerConnection {
    remote: [u8; 32],
    handle: Option<WeakConnectionHandle>,
    selected_at_handshake: String,
    paths: std::collections::BTreeMap<String, LedgerPath>,
}

/// Every connection observed, at most [`LEDGER_CONNECTIONS`]; the oldest closed ones go first.
static LEDGER: Mutex<Vec<(usize, LedgerConnection)>> = Mutex::new(Vec::new());
const LEDGER_CONNECTIONS: usize = 4096;

fn path_class(address: &iroh::TransportAddr) -> String {
    match address {
        iroh::TransportAddr::Ip(socket) => {
            if is_lan(socket.ip()) {
                "direct-lan".to_owned()
            } else {
                "direct-internet".to_owned()
            }
        }
        iroh::TransportAddr::Relay(url) => format!(
            "relay:{}",
            url.host_str().unwrap_or("unknown").trim_end_matches('.')
        ),
        _ => "other".to_owned(),
    }
}

fn is_lan(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
        }
        std::net::IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || (ip.segments()[0] & 0xfe00) == 0xfc00
                || (ip.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

/// Reads `connection`'s paths into its ledger entry: the largest byte count seen per path.
fn read_paths(entry: &mut LedgerConnection, connection: &Connection) {
    for path in connection.paths().iter() {
        let key = format!("{:?}", path.remote_addr());
        let stats = path.stats();
        let bytes = stats.udp_tx.bytes.saturating_add(stats.udp_rx.bytes);
        let held = entry.paths.entry(key).or_insert_with(|| LedgerPath {
            class: path_class(path.remote_addr()),
            ..LedgerPath::default()
        });
        held.bytes = held.bytes.max(bytes);
        held.selected |= path.is_selected();
    }
}

/// Records a connection as its handshake completed (the hook of every bound endpoint).
fn note_path_connection(connection: &Connection) {
    let selected = connection
        .paths()
        .iter()
        .find(|path| path.is_selected())
        .map_or_else(|| "none".to_owned(), |path| path_class(path.remote_addr()));
    let mut entry = LedgerConnection {
        remote: *connection.remote_id().as_bytes(),
        handle: Some(connection.weak_handle()),
        selected_at_handshake: selected,
        paths: std::collections::BTreeMap::new(),
    };
    read_paths(&mut entry, connection);
    let mut ledger = LEDGER.lock().unwrap_or_else(PoisonError::into_inner);
    let id = connection.stable_id();
    if ledger
        .iter()
        .any(|(held, entry)| *held == id && entry.handle.is_some())
    {
        return;
    }
    if ledger.len() >= LEDGER_CONNECTIONS
        && let Some(closed) = ledger.iter().position(|(_, entry)| entry.handle.is_none())
    {
        ledger.remove(closed);
    }
    if ledger.len() < LEDGER_CONNECTIONS {
        ledger.push((id, entry));
    }
}

/// Samples every live connection's path bytes; a closed one keeps its last sample.
pub fn sample_paths() {
    let mut ledger = LEDGER.lock().unwrap_or_else(PoisonError::into_inner);
    for (_, entry) in ledger.iter_mut() {
        let Some(handle) = entry.handle.clone() else {
            continue;
        };
        match handle.upgrade() {
            Some(connection) if connection.close_reason().is_none() => {
                read_paths(entry, &connection);
            }
            Some(connection) => {
                read_paths(entry, &connection);
                entry.handle = None;
            }
            None => entry.handle = None,
        }
    }
}

/// One connection as [`path_ledger`] answers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerEntry {
    /// The remote endpoint, lowercase hex.
    pub remote: String,
    /// The class of the path its handshake selected (`none` when none was).
    pub handshake: String,
    pub live: bool,
    /// Each path: its class, the bytes it carried both ways, and whether it was ever selected.
    pub paths: Vec<(String, u64, bool)>,
}

/// Every connection the ledger holds, after a fresh sample.
#[must_use]
pub fn path_ledger() -> Vec<LedgerEntry> {
    sample_paths();
    let ledger = LEDGER.lock().unwrap_or_else(PoisonError::into_inner);
    ledger
        .iter()
        .map(|(_, entry)| LedgerEntry {
            remote: entry
                .remote
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            handshake: entry.selected_at_handshake.clone(),
            live: entry.handle.is_some(),
            paths: entry
                .paths
                .values()
                .map(|path| (path.class.clone(), path.bytes, path.selected))
                .collect(),
        })
        .collect()
}

/// Bounded loopback hints for isolated multi-process mailbox tests; hints grant no service trust.
static ENDPOINT_HINTS: Mutex<Vec<EndpointAddr>> = Mutex::new(Vec::new());
/// Installs at most eight loopback-only endpoint hints for future LocalOnly binds.
pub fn set_endpoint_hints(hints: Vec<EndpointAddr>) -> Result<(), &'static str> {
    if hints.len() > 8
        || hints.iter().any(|hint| {
            hint.ip_addrs().count() > 16
                || hint.ip_addrs().any(|address| !address.ip().is_loopback())
                || hint.relay_urls().next().is_some()
        })
    {
        return Err("invalid isolated endpoint hints");
    }
    *ENDPOINT_HINTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = hints;
    Ok(())
}
pub(crate) fn install_endpoint_hints(endpoint: &iroh::Endpoint, mode: crate::EndpointMode) {
    if mode != crate::EndpointMode::LocalOnly {
        return;
    }
    let hints = ENDPOINT_HINTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if hints.is_empty() {
        return;
    }
    let lookup = iroh::address_lookup::memory::MemoryLookup::new();
    for hint in hints.iter() {
        lookup.add_endpoint_info(hint.clone());
    }
    if let Ok(router) = endpoint.address_lookup() {
        router.add(lookup);
    }
}

static DHT_BOOTSTRAP_OVERRIDE: Mutex<Option<Vec<String>>> = Mutex::new(None);
/// Restricts an in-process swarm service to the run's own DHT, as its bots' environment does.
pub fn set_dht_bootstrap(nodes: Vec<String>) -> Result<(), &'static str> {
    if nodes.is_empty()
        || nodes.len() > 16
        || nodes.iter().any(|node| {
            node.parse::<std::net::SocketAddr>()
                .map_or(true, |address| !address.ip().is_loopback())
        })
    {
        return Err("invalid isolated DHT bootstrap nodes");
    }
    *DHT_BOOTSTRAP_OVERRIDE
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(nodes);
    Ok(())
}

#[cfg(test)]
mod isolated_tests {
    use super::*;

    #[test]
    fn isolated_hints_refuse_public_addresses_and_relay_routes() {
        let id = iroh::SecretKey::from_bytes(&[9; 32]).public();
        let public = EndpointAddr::new(id).with_ip_addr("192.0.2.1:1234".parse().unwrap());
        assert!(set_endpoint_hints(vec![public]).is_err());
        let relayed =
            EndpointAddr::new(id).with_relay_url("https://relay.example.invalid".parse().unwrap());
        assert!(set_endpoint_hints(vec![relayed]).is_err());
        assert!(set_dht_bootstrap(vec!["192.0.2.1:1234".into()]).is_err());
        assert!(set_dht_bootstrap(Vec::new()).is_err());
    }

    /// Swarm run 2026-12-06 (busy, seed 14, relay path mode): the relay path mode bound every
    /// public endpoint relay-only, socketless, while the app still reasoned as public, so its
    /// transport readiness found no socket and every pairing approval failed. The mode a path
    /// mode binds is the one the app reasons with ([`crate::EndpointMode::bound`]).
    #[test]
    fn path_modes_bind_the_mode_the_app_reasons_with() {
        use crate::EndpointMode::{LocalOnly, Public, RelayOnly};
        for (path, configured, bound) in [
            (PathMode::Default, Public, Public),
            (PathMode::Default, RelayOnly, RelayOnly),
            (PathMode::Relay, Public, RelayOnly),
            (PathMode::Relay, RelayOnly, RelayOnly),
            (PathMode::Direct, Public, Public),
            (PathMode::Direct, RelayOnly, Public),
            (PathMode::Relay, LocalOnly, LocalOnly),
            (PathMode::Direct, LocalOnly, LocalOnly),
        ] {
            assert_eq!(path.binds(configured), bound, "{path:?} {configured:?}");
        }
        // No test here sets the process's path mode, so `bound` is the identity.
        assert_eq!(Public.bound(), Public);
        assert_eq!(RelayOnly.bound(), RelayOnly);
    }
}
