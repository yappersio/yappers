//! Current, bounded transport observations. The endpoint owns its hook and
//! the hook keeps only weak connection handles, preserving close-on-drop.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, OnceLock, PoisonError, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

use hub_core::ids::{AccountId, DeviceId, RoomId};
use iroh::{
    EndpointId,
    endpoint::{AfterHandshakeOutcome, Connection, EndpointHooks, WeakConnectionHandle},
};

use crate::{HubProtocol, resources::HubTransportPath};

const MAX_ENDPOINT_REGISTRIES: usize = 512;
const MAX_OBSERVED_CONNECTIONS: usize = 1024;
type Registries = BTreeMap<EndpointId, Weak<ConnectionObserver>>;
static REGISTRIES: OnceLock<Mutex<Registries>> = OnceLock::new();
#[derive(Clone, Debug)]
struct PurposeTag {
    sequence: u64,
    verified: bool,
    purpose: ConnectionPurpose,
}
type Purposes = BTreeMap<EndpointId, PurposeTag>;
static PURPOSES: OnceLock<Mutex<Purposes>> = OnceLock::new();
static NEXT_PURPOSE_TAG: AtomicU64 = AtomicU64::new(0);

/// What authenticated this connection, attached locally when that protocol
/// had verified the peer. It is never persisted, sent, or inferred from a
/// route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionPurposeKind {
    Friend,
    SpaceMember,
    Mailbox,
    PushGateway,
    Mirror,
    Bot,
    Pairing,
    FriendRequest,
    JoinRequest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionPurpose {
    pub kind: ConnectionPurposeKind,
    pub account_id: Option<AccountId>,
    pub device_id: Option<DeviceId>,
    pub device_generation: Option<u32>,
    pub room_id: Option<RoomId>,
}

impl ConnectionPurpose {
    const fn base(kind: ConnectionPurposeKind) -> Self {
        Self {
            kind,
            account_id: None,
            device_id: None,
            device_generation: None,
            room_id: None,
        }
    }

    #[must_use]
    pub const fn friend(account_id: AccountId) -> Self {
        Self {
            account_id: Some(account_id),
            ..Self::base(ConnectionPurposeKind::Friend)
        }
    }

    #[must_use]
    pub const fn space_member(
        room_id: RoomId,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Self {
        Self {
            account_id: Some(account_id),
            device_id: Some(device_id),
            device_generation: Some(device_generation),
            room_id: Some(room_id),
            ..Self::base(ConnectionPurposeKind::SpaceMember)
        }
    }

    #[must_use]
    pub const fn mailbox() -> Self {
        Self::base(ConnectionPurposeKind::Mailbox)
    }

    #[must_use]
    pub const fn push_gateway() -> Self {
        Self::base(ConnectionPurposeKind::PushGateway)
    }

    #[must_use]
    pub const fn mirror(room_id: RoomId) -> Self {
        Self {
            room_id: Some(room_id),
            ..Self::base(ConnectionPurposeKind::Mirror)
        }
    }

    #[must_use]
    pub const fn bot(account_id: AccountId) -> Self {
        Self {
            account_id: Some(account_id),
            ..Self::base(ConnectionPurposeKind::Bot)
        }
    }

    #[must_use]
    pub const fn pairing() -> Self {
        Self::base(ConnectionPurposeKind::Pairing)
    }

    #[must_use]
    pub const fn friend_request() -> Self {
        Self::base(ConnectionPurposeKind::FriendRequest)
    }

    #[must_use]
    pub const fn join_request() -> Self {
        Self::base(ConnectionPurposeKind::JoinRequest)
    }
}

/// Attaches the local purpose of a peer endpoint whose protocol verified it
/// (a friend, Space member, mirror, bot or a server this device dialed).
/// Bounded and overwritten in place; no wire format and no persistence.
pub fn tag_endpoint_purpose(remote: EndpointId, purpose: ConnectionPurpose) {
    tag(remote, purpose, true);
}

/// Attaches the purpose of a stranger's endpoint: an inbound request
/// protocol tags it before any proof, and any key can open one. Such a tag
/// never replaces a verified one and is the first to go when the map is full,
/// so a flood of fresh keys cannot hide a verified label.
pub fn tag_unverified_endpoint_purpose(remote: EndpointId, purpose: ConnectionPurpose) {
    tag(remote, purpose, false);
}

fn tag(remote: EndpointId, purpose: ConnectionPurpose, verified: bool) {
    let sequence = NEXT_PURPOSE_TAG.fetch_add(1, Ordering::Relaxed);
    let mut purposes = PURPOSES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    insert_purpose(
        &mut purposes,
        remote,
        PurposeTag {
            sequence,
            verified,
            purpose,
        },
    );
}

fn insert_purpose(purposes: &mut Purposes, remote: EndpointId, tag: PurposeTag) {
    if let Some(old) = purposes.get(&remote) {
        if old.verified && !tag.verified {
            return;
        }
    } else if purposes.len() >= MAX_OBSERVED_CONNECTIONS {
        // Replace the least recently tagged stranger first; a verified label
        // only ever makes room for another verified one.
        let oldest = |verified: bool| {
            purposes
                .iter()
                .filter(|(_, old)| old.verified == verified)
                .min_by_key(|(_, old)| old.sequence)
                .map(|(remote, _)| *remote)
        };
        let victim = match oldest(false) {
            Some(stranger) => stranger,
            None if tag.verified => match oldest(true) {
                Some(verified) => verified,
                None => return,
            },
            None => return,
        };
        purposes.remove(&victim);
    }
    purposes.insert(remote, tag);
}

/// The local purpose attached to `remote`, if its protocol authenticated it.
#[must_use]
pub fn endpoint_purpose(remote: EndpointId) -> Option<ConnectionPurpose> {
    PURPOSES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&remote)
        .map(|tag| tag.purpose.clone())
}

/// Drops a purpose when its connection is gone.
pub fn clear_endpoint_purpose(remote: EndpointId) {
    PURPOSES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&remote);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectedEndpointObservation {
    pub endpoint_id: EndpointId,
    pub paths: Vec<HubTransportPath>,
    pub connection_count: u16,
    pub rtt_ms: Option<u32>,
    /// Any live connection to this endpoint carries the mailbox protocol. A
    /// held fact, not a route or latency guess.
    pub mailbox: bool,
    /// Relay hosts selected by live connections, without a scheme or port.
    pub relay_hosts: Vec<String>,
    /// The classes of this endpoint's selected direct paths.
    pub direct_paths: Vec<DirectPathClass>,
    /// First observation of a still-live connection, in Unix milliseconds.
    pub connected_since_ms: Option<u64>,
    /// The local-only purpose the authenticating protocol attached.
    pub purpose: Option<ConnectionPurpose>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectPathClass {
    Lan,
    Internet,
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

/// A relay URL's display host, lowercase and without a port; `None` for an
/// IP literal so a configured address never reaches the snapshot.
#[must_use]
pub fn relay_host_label(url: &iroh::RelayUrl) -> Option<String> {
    match url.host()? {
        url::Host::Domain(domain) => {
            let host = domain.trim_end_matches('.').to_ascii_lowercase();
            (!host.is_empty()).then_some(host)
        }
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => None,
    }
}

/// The selected route of the live connections to one peer: direct, relayed,
/// or both, with the relay URLs that served a relay path, and whether any
/// candidate path is a direct IP path (not only the selected one).
#[cfg(feature = "swarm-hooks")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointConnectionRoute {
    pub direct: bool,
    pub relay: bool,
    pub any_direct: bool,
    pub relay_urls: Vec<iroh::RelayUrl>,
    pub rtt_ms: Option<u32>,
    pub connection_count: u16,
}

/// One relay the endpoint names as a home relay, with its current state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointHomeRelay {
    pub url: iroh::RelayUrl,
    pub connected: bool,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointConnectionSnapshot {
    pub bound_for: std::time::Duration,
    pub peers: Vec<ConnectedEndpointObservation>,
    /// Capacity was reached. Observations are a lower bound for this endpoint lifetime.
    pub partial: bool,
}

#[derive(Debug)]
struct Entry {
    ordinal: u64,
    stable_id: usize,
    connection: WeakConnectionHandle,
    observed_at_ms: u64,
}

#[derive(Debug, Default)]
struct Observations {
    entries: Vec<Entry>,
    ordinal: u64,
    partial: bool,
}

#[derive(Debug)]
pub(crate) struct ConnectionObserver {
    bound_at: std::time::Instant,
    state: Mutex<Observations>,
    capacity: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct ConnectionObserverHook(pub(crate) Arc<ConnectionObserver>);

impl ConnectionObserverHook {
    pub(crate) fn new() -> Self {
        Self(Arc::new(ConnectionObserver {
            bound_at: std::time::Instant::now(),
            state: Mutex::new(Observations::default()),
            capacity: MAX_OBSERVED_CONNECTIONS,
        }))
    }

    /// Called only after a successful bind. A replacement endpoint with the
    /// same key replaces the lookup without retaining its previous endpoint.
    pub(crate) fn register(&self, endpoint_id: EndpointId) {
        let mut registries = REGISTRIES
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        registries.retain(|_, observer| observer.strong_count() > 0);
        if registries.len() < MAX_ENDPOINT_REGISTRIES || registries.contains_key(&endpoint_id) {
            registries.insert(endpoint_id, Arc::downgrade(&self.0));
        }
    }
}

impl EndpointHooks for ConnectionObserverHook {
    async fn after_handshake<'a>(&'a self, connection: &'a Connection) -> AfterHandshakeOutcome {
        self.0.observe(connection);
        // Observation capacity never changes transport admission.
        AfterHandshakeOutcome::Accept
    }
}

impl ConnectionObserver {
    fn observe(&self, connection: &Connection) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.entries.retain(|entry| {
            entry
                .connection
                .upgrade()
                .is_some_and(|connection| connection.close_reason().is_none())
        });
        if state
            .entries
            .iter()
            .any(|entry| entry.stable_id == connection.stable_id())
        {
            return;
        }
        let Some(ordinal) = state.ordinal.checked_add(1) else {
            state.partial = true;
            return;
        };
        if state.entries.len() >= self.capacity {
            state.partial = true;
            return;
        }
        state.ordinal = ordinal;
        state.entries.push(Entry {
            ordinal,
            stable_id: connection.stable_id(),
            connection: connection.weak_handle(),
            observed_at_ms: hub_core::time::unix_now_ms_saturating(),
        });
    }

    fn snapshot(&self) -> EndpointConnectionSnapshot {
        let (entries, partial) = {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            (
                state
                    .entries
                    .iter()
                    .map(|entry| {
                        (
                            entry.ordinal,
                            entry.observed_at_ms,
                            entry.connection.clone(),
                        )
                    })
                    .collect::<Vec<_>>(),
                state.partial,
            )
        };
        // The registry lock is released before reading live transport paths.
        let mut peers: BTreeMap<EndpointId, ConnectedEndpointObservation> = BTreeMap::new();
        let mut dead = BTreeSet::new();
        for (ordinal, observed_at_ms, handle) in entries {
            let Some(connection) = handle
                .upgrade()
                .filter(|connection| connection.close_reason().is_none())
            else {
                dead.insert(ordinal);
                continue;
            };
            let paths = connection.paths();
            let selected = paths.iter().find(|path| path.is_selected());
            let path = match &selected {
                Some(path) if path.is_ip() => HubTransportPath::Direct,
                Some(path) if path.is_relay() => HubTransportPath::Relay,
                _ => HubTransportPath::Unknown,
            };
            let rtt_ms = selected
                .as_ref()
                .and_then(|path| connection.rtt(path.id()))
                .map(|rtt| u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX));
            let remote = connection.remote_id();
            let peer = peers
                .entry(remote)
                .or_insert_with(|| ConnectedEndpointObservation {
                    endpoint_id: remote,
                    paths: Vec::new(),
                    connection_count: 0,
                    rtt_ms: None,
                    mailbox: false,
                    relay_hosts: Vec::new(),
                    direct_paths: Vec::new(),
                    connected_since_ms: Some(observed_at_ms),
                    purpose: None,
                });
            if !peer.paths.contains(&path) {
                peer.paths.push(path);
            }
            peer.mailbox |= connection.alpn() == HubProtocol::Mailbox.alpn();
            if let Some(selected) = &selected {
                match selected.remote_addr() {
                    iroh::TransportAddr::Relay(url) => {
                        if let Some(host) = relay_host_label(url)
                            && peer.relay_hosts.len() < 4
                            && !peer.relay_hosts.contains(&host)
                        {
                            peer.relay_hosts.push(host);
                        }
                    }
                    iroh::TransportAddr::Ip(address) => {
                        let class = if is_lan(address.ip()) {
                            DirectPathClass::Lan
                        } else {
                            DirectPathClass::Internet
                        };
                        if peer.direct_paths.len() < 2 && !peer.direct_paths.contains(&class) {
                            peer.direct_paths.push(class);
                        }
                    }
                    _ => {}
                }
            }
            peer.connection_count = peer.connection_count.saturating_add(1);
            peer.rtt_ms = match (peer.rtt_ms, rtt_ms) {
                (Some(left), Some(right)) => Some(left.min(right)),
                (left, right) => left.or(right),
            };
            peer.connected_since_ms = Some(
                peer.connected_since_ms
                    .map_or(observed_at_ms, |at| at.min(observed_at_ms)),
            );
        }
        if !dead.is_empty() {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            // Ordinals distinguish a newly registered connection from a dead
            // observation even if the transport allocator reuses its stable id.
            state.entries.retain(|entry| !dead.contains(&entry.ordinal));
        }
        // A purpose lives only while its peer has a live connection on some
        // endpoint of this process: another account's endpoint keeps its own.
        let live: BTreeSet<EndpointId> = peers.keys().copied().collect();
        let stale: Vec<EndpointId> = PURPOSES
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .filter(|remote| !live.contains(*remote))
            .copied()
            .collect();
        let elsewhere = if stale.is_empty() {
            BTreeSet::new()
        } else {
            live_remotes_except(self)
        };
        let mut purposes = PURPOSES
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for remote in stale {
            if !elsewhere.contains(&remote) {
                purposes.remove(&remote);
            }
        }
        for (remote, peer) in peers.iter_mut() {
            peer.purpose = purposes.get(remote).map(|tag| tag.purpose.clone());
        }
        EndpointConnectionSnapshot {
            bound_for: self.bound_at.elapsed(),
            peers: peers.into_values().collect(),
            partial,
        }
    }

    #[cfg(feature = "swarm-hooks")]
    fn route(&self, remote: EndpointId) -> Option<EndpointConnectionRoute> {
        let handles = {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state
                .entries
                .iter()
                .map(|entry| entry.connection.clone())
                .collect::<Vec<_>>()
        };
        let mut route = EndpointConnectionRoute {
            direct: false,
            relay: false,
            any_direct: false,
            relay_urls: Vec::new(),
            rtt_ms: None,
            connection_count: 0,
        };
        for handle in handles {
            let Some(connection) = handle
                .upgrade()
                .filter(|connection| connection.close_reason().is_none())
            else {
                continue;
            };
            if connection.remote_id() != remote {
                continue;
            }
            route.connection_count = route.connection_count.saturating_add(1);
            let paths = connection.paths();
            if paths.iter().any(|path| path.is_ip()) {
                route.any_direct = true;
            }
            let Some(selected) = paths.iter().find(|path| path.is_selected()) else {
                continue;
            };
            if selected.is_ip() {
                route.direct = true;
            } else if selected.is_relay() {
                route.relay = true;
                if let iroh::TransportAddr::Relay(url) = selected.remote_addr()
                    && !route.relay_urls.contains(url)
                {
                    route.relay_urls.push(url.clone());
                }
            }
            let rtt_ms = connection
                .rtt(selected.id())
                .map(|rtt| u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX));
            route.rtt_ms = match (route.rtt_ms, rtt_ms) {
                (Some(left), Some(right)) => Some(left.min(right)),
                (left, right) => left.or(right),
            };
        }
        (route.connection_count > 0).then_some(route)
    }
}

/// Current connections of the newly bound endpoint with this local identity.
/// `None` means observations are unavailable, not that the endpoint has no peers.
#[must_use]
pub fn endpoint_connection_snapshot(
    local_endpoint: EndpointId,
) -> Option<EndpointConnectionSnapshot> {
    Some(observer_for(local_endpoint)?.snapshot())
}

/// The selected route of this endpoint's live connections to `remote`:
/// direct, relayed (with the relay URLs), or both. `None` when no connection
/// is observed.
#[cfg(feature = "swarm-hooks")]
#[must_use]
pub fn endpoint_connection_route(
    local_endpoint: EndpointId,
    remote: EndpointId,
) -> Option<EndpointConnectionRoute> {
    observer_for(local_endpoint)?.route(remote)
}

/// [`endpoint_connection_route`] for a protocol-side endpoint id.
#[cfg(feature = "swarm-hooks")]
#[must_use]
pub fn endpoint_connection_route_to(
    local_endpoint: EndpointId,
    remote: hub_core::ids::IrohEndpointId,
) -> Option<EndpointConnectionRoute> {
    let remote = EndpointId::from_bytes(remote.as_bytes()).ok()?;
    endpoint_connection_route(local_endpoint, remote)
}

/// The home relays the endpoint currently names, connected or not.
#[must_use]
pub fn endpoint_home_relays(endpoint: &iroh::Endpoint) -> Vec<EndpointHomeRelay> {
    use iroh::Watcher;

    endpoint
        .home_relay_status()
        .get()
        .into_iter()
        .map(|status| EndpointHomeRelay {
            url: status.url().clone(),
            connected: status.is_connected(),
            last_error: status.last_error().map(ToString::to_string),
        })
        .collect()
}

fn observer_for(local_endpoint: EndpointId) -> Option<Arc<ConnectionObserver>> {
    let mut registries = REGISTRIES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    registries.retain(|_, observer| observer.strong_count() > 0);
    registries.get(&local_endpoint)?.upgrade()
}

/// The remotes with a live connection on any observed endpoint but `this`.
fn live_remotes_except(this: &ConnectionObserver) -> BTreeSet<EndpointId> {
    let observers: Vec<Arc<ConnectionObserver>> = REGISTRIES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .values()
        .filter_map(Weak::upgrade)
        .filter(|observer| !std::ptr::eq(Arc::as_ptr(observer), this))
        .collect();
    let mut live = BTreeSet::new();
    for observer in observers {
        let handles: Vec<WeakConnectionHandle> = observer
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .iter()
            .map(|entry| entry.connection.clone())
            .collect();
        live.extend(handles.iter().filter_map(|handle| {
            handle
                .upgrade()
                .filter(|connection| connection.close_reason().is_none())
                .map(|connection| connection.remote_id())
        }));
    }
    live
}

/// The peers `local_endpoint` has an open connection with now, whatever protocol it carries:
/// devices that answer. Empty when the endpoint is not observed.
#[must_use]
pub fn live_peers(local_endpoint: EndpointId) -> BTreeSet<hub_core::ids::IrohEndpointId> {
    let Some(observer) = observer_for(local_endpoint) else {
        return BTreeSet::new();
    };
    let handles: Vec<WeakConnectionHandle> = observer
        .state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entries
        .iter()
        .map(|entry| entry.connection.clone())
        .collect();
    handles
        .iter()
        .filter_map(WeakConnectionHandle::upgrade)
        .filter(|connection| connection.close_reason().is_none())
        .map(|connection| {
            hub_core::ids::IrohEndpointId::from_bytes(*connection.remote_id().as_bytes())
        })
        .collect()
}

/// The protocols whose open connections a relay change must not break while they run on
/// a direct path: a DM call's audio, a voice channel's links (its screen shares too), a
/// screen share's data, and a file transfer.
const LIVE_ALPNS: [&[u8]; 3] = [
    hub_core::ALPN_VOICE_LINK,
    crate::router::HubProtocol::LiveAudio.alpn(),
    iroh_blobs::ALPN,
];

/// The open connections of the endpoint `local_endpoint` that carry a call, a screen share
/// or a file transfer ([`LIVE_ALPNS`]) over a direct path, as weak handles: a rebind of the
/// endpoint would break them, while a dead relay does not. Their `closed()` tells when they
/// end without keeping them open. Empty when the endpoint is not observed.
#[must_use]
pub fn direct_live_connections(local_endpoint: EndpointId) -> Vec<WeakConnectionHandle> {
    live_connections_where(local_endpoint, runs_direct)
}

/// As [`direct_live_connections`], whatever path they run on: a rebind for another reason than a
/// dead relay breaks a relayed call too.
#[must_use]
pub fn live_connections(local_endpoint: EndpointId) -> Vec<WeakConnectionHandle> {
    live_connections_where(local_endpoint, |_| true)
}

fn live_connections_where(
    local_endpoint: EndpointId,
    on_path: impl Fn(&Connection) -> bool,
) -> Vec<WeakConnectionHandle> {
    let observer = {
        let mut registries = REGISTRIES
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        registries.retain(|_, observer| observer.strong_count() > 0);
        match registries.get(&local_endpoint).and_then(Weak::upgrade) {
            Some(observer) => observer,
            None => return Vec::new(),
        }
    };
    let handles = {
        let state = observer
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state
            .entries
            .iter()
            .map(|entry| entry.connection.clone())
            .collect::<Vec<_>>()
    };
    handles
        .into_iter()
        .filter(|handle| {
            handle.upgrade().is_some_and(|connection| {
                connection.close_reason().is_none()
                    && LIVE_ALPNS.contains(&connection.alpn())
                    && on_path(&connection)
            })
        })
        .collect()
}

/// Whether `connection` runs on a direct path: its selected path, or, before one is
/// selected, any of its paths.
fn runs_direct(connection: &Connection) -> bool {
    let paths = connection.paths();
    match paths.iter().find(|path| path.is_selected()) {
        Some(selected) => selected.is_ip(),
        None => paths.iter().any(|path| path.is_ip()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EndpointConfig, EndpointMode};
    use iroh::{Endpoint, SecretKey, endpoint::VarInt};
    use std::time::Duration;
    use tokio::time::timeout;

    async fn endpoint(marker: u8) -> Endpoint {
        EndpointConfig::new(
            SecretKey::from_bytes(&[marker; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap()
    }

    async fn connect(
        client: &Endpoint,
        server: &Endpoint,
        alpn: &'static [u8],
    ) -> (Connection, Connection) {
        let accept = async {
            server
                .accept()
                .await
                .expect("receive actual connection")
                .await
                .expect("complete TLS")
        };
        let dial = client.connect(server.addr(), alpn);
        let (accepted, outgoing) =
            timeout(Duration::from_secs(5), async { tokio::join!(accept, dial) })
                .await
                .unwrap();
        (outgoing.unwrap(), accepted)
    }

    #[cfg(feature = "swarm-hooks")]
    #[tokio::test]
    async fn a_direct_connection_maps_to_a_direct_route() {
        let client = endpoint(0x8e).await;
        let server = endpoint(0x8f).await;
        server.set_alpns(vec![b"route/direct".to_vec()]);
        let (outgoing, incoming) = connect(&client, &server, b"route/direct").await;
        let route = endpoint_connection_route(client.id(), server.id())
            .expect("the direct connection is observed");
        let peer = endpoint_connection_snapshot(client.id())
            .unwrap()
            .peers
            .into_iter()
            .find(|peer| peer.endpoint_id == server.id())
            .unwrap();
        assert_eq!(peer.direct_paths, vec![DirectPathClass::Lan]);
        assert!(peer.relay_hosts.is_empty());
        assert!(peer.connected_since_ms.is_some_and(|at| at > 0));
        assert!(route.direct);
        assert!(!route.relay);
        assert!(route.any_direct);
        assert!(route.relay_urls.is_empty());
        assert_eq!(route.connection_count, 1);
        assert!(
            endpoint_connection_route_to(
                client.id(),
                hub_core::ids::IrohEndpointId::from_bytes(*server.id().as_bytes())
            )
            .is_some()
        );
        outgoing.close(VarInt::from_u32(0), b"done");
        drop(incoming);
        client.close().await;
        server.close().await;
    }

    #[cfg(feature = "swarm-hooks")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_relayed_connection_maps_to_the_relay_url_and_home() {
        use iroh::test_utils::run_relay_server;

        let (_map, url, relay_server) = run_relay_server().await.expect("start a local test relay");
        let choice = crate::RelayChoice::Custom(
            crate::CustomRelays::parse(&[url.as_str()]).expect("the test relay URL"),
        );
        let bind = |marker: u8| {
            let choice = choice.clone();
            async move {
                crate::EndpointConfig::new(
                    SecretKey::from_bytes(&[marker; 32]),
                    EndpointMode::RelayOnly,
                )
                .relays(choice)
                .insecure_test_relays()
                .test_lan_bindings(Vec::new())
                .test_pkarr_relays(Vec::new())
                .bind()
                .await
                .expect("bind a relay-only endpoint")
            }
        };
        let client = bind(0x8c).await;
        let server = bind(0x8d).await;
        timeout(Duration::from_secs(30), async {
            tokio::join!(client.online(), server.online())
        })
        .await
        .expect("both relay-only endpoints come online");
        let alpn: &'static [u8] = b"route/relay";
        server.set_alpns(vec![alpn.to_vec()]);
        let (outgoing, incoming) = connect(&client, &server, alpn).await;
        let route = match timeout(Duration::from_secs(10), async {
            loop {
                if let Some(route) = endpoint_connection_route(client.id(), server.id()) {
                    return route;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        {
            Ok(route) => route,
            Err(_) => panic!(
                "the relayed connection is not observed: snapshot {:?}",
                endpoint_connection_snapshot(client.id())
            ),
        };
        let peer = endpoint_connection_snapshot(client.id())
            .unwrap()
            .peers
            .into_iter()
            .find(|peer| peer.endpoint_id == server.id())
            .unwrap();
        assert!(
            peer.relay_hosts.is_empty(),
            "the test relay is an IP literal"
        );
        assert!(route.relay, "selected path is relay: {route:?}");
        assert!(!route.direct, "selected path is not direct: {route:?}");
        assert!(!route.any_direct, "relay-only has no IP path: {route:?}");
        assert!(
            route.relay_urls.iter().any(|relay| relay == &url),
            "the selected relay URL is reported: {:?}",
            route.relay_urls
        );
        let home = endpoint_home_relays(&client);
        assert!(
            home.iter().any(|relay| relay.url == url && relay.connected),
            "the test relay is the home relay: {home:?}"
        );
        outgoing.close(VarInt::from_u32(0), b"done");
        drop(incoming);
        client.close().await;
        server.close().await;
        relay_server.shutdown().await.expect("stop the test relay");
    }

    #[test]
    fn relay_hosts_are_domains_without_a_scheme_or_port() {
        let domain = "https://eu-1.relay.yappers.io:8443/"
            .parse::<iroh::RelayUrl>()
            .unwrap();
        assert_eq!(
            relay_host_label(&domain),
            Some("eu-1.relay.yappers.io".to_owned())
        );
        let ip = "https://192.0.2.7:8443/".parse::<iroh::RelayUrl>().unwrap();
        assert_eq!(relay_host_label(&ip), None);
    }

    fn purpose_endpoint_id(index: u64) -> EndpointId {
        let mut bytes = [0_u8; 32];
        bytes[..8].copy_from_slice(&index.to_be_bytes());
        SecretKey::from_bytes(&bytes).public()
    }

    fn purpose_tag(sequence: usize, verified: bool, purpose: ConnectionPurpose) -> PurposeTag {
        PurposeTag {
            sequence: u64::try_from(sequence).unwrap(),
            verified,
            purpose,
        }
    }

    #[test]
    fn a_full_purpose_map_evicts_the_least_recently_tagged_endpoint() {
        let mut purposes = Purposes::new();
        let ids = (0..MAX_OBSERVED_CONNECTIONS)
            .map(|index| purpose_endpoint_id(u64::try_from(index).unwrap()))
            .collect::<Vec<_>>();
        for (sequence, remote) in ids.iter().enumerate() {
            insert_purpose(
                &mut purposes,
                *remote,
                purpose_tag(sequence, true, ConnectionPurpose::mailbox()),
            );
        }
        let renewed = ids[0];
        insert_purpose(
            &mut purposes,
            renewed,
            purpose_tag(
                MAX_OBSERVED_CONNECTIONS + 1,
                true,
                ConnectionPurpose::mailbox(),
            ),
        );
        let newest = purpose_endpoint_id(u64::try_from(MAX_OBSERVED_CONNECTIONS).unwrap());
        insert_purpose(
            &mut purposes,
            newest,
            purpose_tag(
                MAX_OBSERVED_CONNECTIONS + 2,
                true,
                ConnectionPurpose::mailbox(),
            ),
        );

        assert_eq!(purposes.len(), MAX_OBSERVED_CONNECTIONS);
        assert!(purposes.contains_key(&renewed), "the renewed label stays");
        assert!(purposes.contains_key(&newest), "the newest label arrives");
        assert!(
            !purposes.contains_key(&ids[1]),
            "the least recently tagged entry is replaced"
        );
    }

    /// M10: a flood of fresh stranger keys on a request protocol never evicts
    /// a verified label, and a stranger tag never overwrites one.
    #[test]
    fn stranger_tags_never_evict_or_overwrite_a_verified_label() {
        let mut purposes = Purposes::new();
        let friend = purpose_endpoint_id(u64::MAX);
        let account = hub_core::ids::AccountId::from_bytes([0x61; 32]);
        insert_purpose(
            &mut purposes,
            friend,
            purpose_tag(0, true, ConnectionPurpose::friend(account)),
        );
        for index in 0..2 * MAX_OBSERVED_CONNECTIONS {
            insert_purpose(
                &mut purposes,
                purpose_endpoint_id(u64::try_from(index).unwrap()),
                purpose_tag(index + 1, false, ConnectionPurpose::friend_request()),
            );
        }
        assert_eq!(purposes.len(), MAX_OBSERVED_CONNECTIONS);
        insert_purpose(
            &mut purposes,
            friend,
            purpose_tag(
                3 * MAX_OBSERVED_CONNECTIONS,
                false,
                ConnectionPurpose::pairing(),
            ),
        );
        assert_eq!(
            purposes.get(&friend).map(|tag| tag.purpose.clone()),
            Some(ConnectionPurpose::friend(account)),
            "the verified friend label survives the flood and the request tag"
        );

        // A map full of verified labels drops a new stranger tag, never a label.
        let mut verified = Purposes::new();
        for index in 0..MAX_OBSERVED_CONNECTIONS {
            insert_purpose(
                &mut verified,
                purpose_endpoint_id(u64::try_from(index).unwrap()),
                purpose_tag(index, true, ConnectionPurpose::mailbox()),
            );
        }
        let stranger = purpose_endpoint_id(u64::MAX - 1);
        insert_purpose(
            &mut verified,
            stranger,
            purpose_tag(
                MAX_OBSERVED_CONNECTIONS,
                false,
                ConnectionPurpose::join_request(),
            ),
        );
        assert!(!verified.contains_key(&stranger));
        assert_eq!(verified.len(), MAX_OBSERVED_CONNECTIONS);
    }

    /// M10: one endpoint's snapshot keeps the purpose of a remote that is
    /// live on another endpoint of the same process (another account).
    #[tokio::test]
    async fn a_snapshot_keeps_the_purposes_of_another_endpoints_live_peers() {
        let observing = endpoint(0xa1).await;
        let other = endpoint(0xa2).await;
        let remote = endpoint(0xa3).await;
        remote.set_alpns(vec![HubProtocol::FriendPacket.alpn().to_vec()]);
        let (link, inbound) = connect(&other, &remote, HubProtocol::FriendPacket.alpn()).await;
        let account = hub_core::ids::AccountId::from_bytes([0xa4; 32]);
        tag_endpoint_purpose(remote.id(), ConnectionPurpose::friend(account));

        let snapshot = endpoint_connection_snapshot(observing.id()).unwrap();
        assert!(snapshot.peers.is_empty());
        assert_eq!(
            endpoint_purpose(remote.id()),
            Some(ConnectionPurpose::friend(account)),
            "another endpoint's live peer keeps its label"
        );

        drop((link, inbound));
        clear_endpoint_purpose(remote.id());
        observing.close().await;
        other.close().await;
        remote.close().await;
    }

    #[tokio::test]
    async fn a_purpose_tag_names_the_authenticated_peer_and_clears_with_its_connection() {
        let client = endpoint(0x92).await;
        let server = endpoint(0x93).await;
        server.set_alpns(vec![HubProtocol::FriendPacket.alpn().to_vec()]);
        let (outgoing, incoming) =
            connect(&client, &server, HubProtocol::FriendPacket.alpn()).await;
        let account = hub_core::ids::AccountId::from_bytes([0x94; 32]);
        tag_endpoint_purpose(server.id(), ConnectionPurpose::friend(account));
        let peer = endpoint_connection_snapshot(client.id())
            .unwrap()
            .peers
            .into_iter()
            .find(|peer| peer.endpoint_id == server.id())
            .unwrap();
        assert_eq!(peer.purpose, Some(ConnectionPurpose::friend(account)));
        outgoing.close(iroh::endpoint::VarInt::from_u32(0), b"done");
        tokio::time::timeout(Duration::from_secs(5), incoming.closed())
            .await
            .unwrap();
        assert!(
            endpoint_connection_snapshot(client.id())
                .unwrap()
                .peers
                .is_empty()
        );
        assert_eq!(endpoint_purpose(server.id()), None);
        clear_endpoint_purpose(server.id());
        client.close().await;
        server.close().await;
    }

    #[tokio::test]
    async fn a_mailbox_connection_is_marked_without_guessing_from_its_route() {
        let client = endpoint(0xb1).await;
        let server = endpoint(0x90).await;
        let other = endpoint(0x91).await;
        server.set_alpns(vec![HubProtocol::Mailbox.alpn().to_vec()]);
        other.set_alpns(vec![HubProtocol::FriendPacket.alpn().to_vec()]);
        let (mailbox_link, mailbox_inbound) =
            connect(&client, &server, HubProtocol::Mailbox.alpn()).await;
        let (person_link, person_inbound) =
            connect(&client, &other, HubProtocol::FriendPacket.alpn()).await;
        let snapshot = endpoint_connection_snapshot(client.id()).unwrap();
        let mailbox = snapshot
            .peers
            .iter()
            .find(|peer| peer.endpoint_id == server.id())
            .unwrap();
        let person = snapshot
            .peers
            .iter()
            .find(|peer| peer.endpoint_id == other.id())
            .unwrap();
        assert!(mailbox.mailbox);
        assert!(!person.mailbox);
        drop((mailbox_link, mailbox_inbound, person_link, person_inbound));
        client.close().await;
        server.close().await;
        other.close().await;
    }

    #[tokio::test]
    async fn raw_alpns_are_observed_both_ways_and_dedup_by_endpoint_not_connection() {
        let client = endpoint(0x81).await;
        let server = endpoint(0x82).await;
        let other = endpoint(0x83).await;
        server.set_alpns(vec![b"raw/one".to_vec(), b"raw/two".to_vec()]);
        other.set_alpns(vec![b"raw/one".to_vec()]);
        let (first, inbound) = connect(&client, &server, b"raw/one").await;
        let (second, second_inbound) = connect(&client, &server, b"raw/two").await;
        let (third, third_inbound) = connect(&client, &other, b"raw/one").await;
        let snapshot = endpoint_connection_snapshot(client.id()).unwrap();
        assert_eq!(
            snapshot.peers.len(),
            2,
            "separate authenticated endpoints remain distinct"
        );
        let peer = snapshot
            .peers
            .iter()
            .find(|peer| peer.endpoint_id == server.id())
            .unwrap();
        assert_eq!(peer.connection_count, 2);
        assert!(peer.paths.contains(&HubTransportPath::Direct));
        let reverse = endpoint_connection_snapshot(server.id()).unwrap();
        assert_eq!(reverse.peers.len(), 1);
        assert_eq!(reverse.peers[0].endpoint_id, client.id());
        assert_eq!(reverse.peers[0].connection_count, 2);
        first.close(VarInt::from_u32(0), b"closed");
        inbound.closed().await;
        assert_eq!(
            endpoint_connection_snapshot(client.id())
                .unwrap()
                .peers
                .iter()
                .find(|peer| peer.endpoint_id == server.id())
                .unwrap()
                .connection_count,
            1
        );
        drop((first, inbound, second, second_inbound, third, third_inbound));
        client.close().await;
        server.close().await;
        other.close().await;
    }

    /// A call on a direct path counts as live until it closes; another protocol on a
    /// direct path does not. Either shows its peer answers.
    #[tokio::test]
    async fn a_direct_call_is_live_until_it_closes() {
        let client = endpoint(0x8a).await;
        let server = endpoint(0x8b).await;
        let call = crate::router::HubProtocol::LiveAudio.alpn();
        server.set_alpns(vec![call.to_vec(), b"other/one".to_vec()]);
        let (other, other_inbound) = connect(&client, &server, b"other/one").await;
        assert!(direct_live_connections(client.id()).is_empty());

        let (outgoing, incoming) = connect(&client, &server, call).await;
        // The hooks observe a connection just after its handshake.
        let live = timeout(Duration::from_secs(5), async {
            loop {
                let live = direct_live_connections(client.id());
                if !live.is_empty() && !direct_live_connections(server.id()).is_empty() {
                    return live;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("both ends observe the call");
        assert_eq!(live.len(), 1);
        assert_eq!(direct_live_connections(server.id()).len(), 1);
        let answering = BTreeSet::from([hub_core::ids::IrohEndpointId::from_bytes(
            *server.id().as_bytes(),
        )]);
        assert_eq!(live_peers(client.id()), answering);
        outgoing.close(VarInt::from_u32(0), b"hung up");
        assert!(all_close(live).await);
        timeout(Duration::from_secs(5), incoming.closed())
            .await
            .unwrap();
        assert!(direct_live_connections(client.id()).is_empty());
        assert_eq!(live_peers(client.id()), answering);
        other.close(VarInt::from_u32(0), b"closed");
        assert!(live_peers(client.id()).is_empty());
        drop((other, other_inbound, outgoing, incoming));
        client.close().await;
        server.close().await;
    }

    /// Waits for every handle's close, at most five seconds.
    async fn all_close(handles: Vec<WeakConnectionHandle>) -> bool {
        let closes: Vec<_> = handles.iter().map(WeakConnectionHandle::closed).collect();
        timeout(Duration::from_secs(5), async {
            for closed in closes {
                closed.await;
            }
        })
        .await
        .is_ok()
    }

    #[tokio::test]
    async fn observational_weak_handles_do_not_keep_ownerless_transport_alive() {
        let client = endpoint(0x84).await;
        let server = endpoint(0x85).await;
        server.set_alpns(vec![b"weak/drop".to_vec()]);
        let (outgoing, incoming) = connect(&client, &server, b"weak/drop").await;
        let closed = outgoing.weak_handle().closed();
        assert_eq!(
            endpoint_connection_snapshot(client.id())
                .unwrap()
                .peers
                .len(),
            1
        );
        drop(outgoing);
        assert!(
            timeout(Duration::from_secs(5), closed)
                .await
                .unwrap()
                .is_some()
        );
        timeout(Duration::from_secs(5), incoming.closed())
            .await
            .unwrap();
        assert!(
            endpoint_connection_snapshot(client.id())
                .unwrap()
                .peers
                .is_empty()
        );
        drop(incoming);
        client.close().await;
        server.close().await;
    }

    #[tokio::test]
    async fn capacity_only_limits_observation_and_does_not_reject_transport() {
        let client = endpoint(0x86).await;
        let server = endpoint(0x87).await;
        server.set_alpns(vec![b"cap/one".to_vec(), b"cap/two".to_vec()]);
        let (first, inbound) = connect(&client, &server, b"cap/one").await;
        let (second, other_inbound) = connect(&client, &server, b"cap/two").await;
        let hook = ConnectionObserverHook(Arc::new(ConnectionObserver {
            bound_at: std::time::Instant::now(),
            state: Mutex::new(Observations::default()),
            capacity: 1,
        }));
        assert!(matches!(
            hook.after_handshake(&first).await,
            AfterHandshakeOutcome::Accept
        ));
        assert!(matches!(
            hook.after_handshake(&second).await,
            AfterHandshakeOutcome::Accept
        ));
        let snapshot = hook.0.snapshot();
        assert!(snapshot.partial);
        assert_eq!(snapshot.peers[0].connection_count, 1);
        first.close(VarInt::from_u32(0), b"closed");
        inbound.closed().await;
        hook.0.observe(&second);
        assert_eq!(hook.0.snapshot().peers[0].connection_count, 1);
        assert_eq!(hook.0.state.lock().unwrap().entries.len(), 1);
        drop((first, inbound, second, other_inbound));
        client.close().await;
        server.close().await;
    }

    #[tokio::test]
    async fn endpoint_replacement_starts_fresh_observation_lifetime() {
        let client = endpoint(0x88).await;
        let server = endpoint(0x89).await;
        server.set_alpns(vec![b"replace".to_vec()]);
        let (outgoing, incoming) = connect(&client, &server, b"replace").await;
        let local = client.id();
        assert_eq!(endpoint_connection_snapshot(local).unwrap().peers.len(), 1);
        client.close().await;
        drop((outgoing, incoming, client));
        let replacement = endpoint(0x88).await;
        assert_eq!(replacement.id(), local);
        assert!(
            endpoint_connection_snapshot(local)
                .unwrap()
                .peers
                .is_empty()
        );
        replacement.close().await;
        server.close().await;
    }
}
