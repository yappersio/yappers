#[cfg(any(test, feature = "test-support"))]
mod local_tests;
mod private_lan;
mod unpublished;
pub use private_lan::{LanBinding, PrivateLanWatch, is_private_lan_address};
use unpublished::{DiscoveryMode, trusted_relay_map};

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    num::NonZeroU16,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    ids::IrohEndpointId as CoreEndpointId,
    limits::{DIRECT_ADDRESS_STRING_BYTES, RELAY_URL_BYTES},
    manifest::{DeviceRouteEnvelope, DirectRouteAddress},
};

use iroh::{
    Endpoint, EndpointId, RelayMap, RelayMode, RelayUrl, SecretKey,
    address_lookup::{
        AddrFilter, AddressLookup, AddressLookupBuilder, AddressLookupBuilderError, EndpointInfo,
        Error as AddressLookupError, Item as AddressLookupItem, PkarrResolver,
    },
    endpoint::{
        BindError, BindOpts, Builder, PortmapperConfig, QuicTransportConfig, VarInt, presets,
    },
};
use n0_future::boxed::BoxStream;
use url::Url;

use crate::relays::{RelayChoice, RelayTls, bundled_pkarr_relays};
use pkarr_found::PkarrFound;

const TRANSPORT_MAX_BIDI_STREAMS: u32 = 8;
/// One stream's receive window: QUIC's default, the bandwidth-delay product
/// of 100 Mbit/s at a 100 ms round trip, pinned so the connection window
/// below stays sized against it.
const TRANSPORT_STREAM_RECEIVE_WINDOW_BYTES: u32 = 1_250_000;
/// One stream's receive window on a blob fetch dial (P7 4.6): 7.5 MB, the
/// bandwidth-delay product of 100 Mbit/s at a 600 ms round trip (200 Mbit/s
/// at 300 ms), so one GET over a far but steady path is held by the link,
/// not by the window. At 2.5 MB a 300 ms round trip held one GET to
/// 57 Mbit/s on a 100 Mbit/s link (`endpoint/rtt_bench_tests.rs`). What a
/// connection buffers unread stays bounded by its 16 MiB connection window.
const TRANSPORT_BLOB_FETCH_STREAM_RECEIVE_WINDOW_BYTES: u32 = 7_500_000;
/// iroh keeps a relay path for 30 s so a relay reconnect after a network change is
/// survived (`RELAY_PATH_MAX_IDLE_TIMEOUT` in iroh 1.3); a shorter connection timeout
/// would cancel that. QUIC uses the lower of both peers' values.
const TRANSPORT_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const TRANSPORT_DATAGRAM_RECEIVE_BUFFER_BYTES: usize = 64 * 1024;
pub(crate) const TRANSPORT_DATAGRAM_SEND_BUFFER_BYTES: usize = 16 * 1024;

/// How often a public endpoint publishes its address record again while it
/// is unchanged, in place of iroh's five minutes: the operator's pkarr relay
/// keeps a record for days, and every device behind one IP address shares
/// that relay's limit on writes
/// ([`crate::short_code_registry::RELAY_IP_WRITE_REFILL`]). A changed record,
/// a new home relay, still goes out at the relay's next turn.
pub const ADDRESS_RECORD_REPUBLISH_EVERY: Duration = Duration::from_secs(15 * 60);

/// Discovery and relay policy applied when binding a Hub endpoint. The
/// public modes use the operator's own services alone: its relays
/// ([`crate::relays::default_relay_map`]) unless custom ones are chosen, and
/// address lookup on its pkarr relays
/// ([`crate::relays::BUNDLED_PKARR_RELAY_URLS`]) whatever the relays, which a
/// dial waits for only toward a peer on other relays (`HomeRelayHint`);
/// never n0's public relays or `dns.iroh.link`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointMode {
    /// Direct paths and relay assistance with address lookup, for normal
    /// clients.
    Public,
    /// Relays only, with address lookup: privacy mode, and transport
    /// measurement and diagnostics. It sends only through the relays its user
    /// chose (`crate::relays::trusted`, R7-4), and directly only on the local
    /// network, from its private interface addresses (`private_lan`).
    RelayOnly,
    /// Loopback-only direct transport with no discovery or relay services.
    LocalOnly,
}

impl EndpointMode {
    /// The mode an endpoint configured as `self` binds as ([`EndpointConfig::bind`]): `self`
    /// in every shipped build. Test-only: the bot swarm's path modes (`swarm_hooks`) bind
    /// another one. Whatever reasons about a bound endpoint by its mode -- transport
    /// readiness, pairing addresses -- takes this one.
    #[must_use]
    pub fn bound(self) -> Self {
        #[cfg(feature = "swarm-hooks")]
        let mode = crate::swarm_hooks::path_mode().binds(self);
        #[cfg(not(feature = "swarm-hooks"))]
        let mode = self;
        mode
    }
}

/// Inputs required to bind one stable device transport identity.
pub struct EndpointConfig {
    secret_key: SecretKey,
    mode: EndpointMode,
    local_port: Option<NonZeroU16>,
    bind_port: Option<NonZeroU16>,
    relays: RelayChoice,
    tls: RelayTls,
    /// PRIV-5: whether an unchanged address record keeps its signed timestamp.
    coarse_address_timestamps: Option<Arc<AtomicBool>>,
    /// The DHT node the endpoint publishes to and resolves on, in place of
    /// the process's installed one (`crate::dht`).
    dht: Option<std::sync::Arc<crate::dht::DhtNode>>,
    /// The pkarr relays a test's endpoint looks addresses up on, in place
    /// of the bundled ones.
    #[cfg(any(test, feature = "test-support"))]
    pkarr_relays: Option<Vec<Url>>,
    /// The private addresses a test's privacy-mode endpoint binds, in place
    /// of the device's interfaces.
    #[cfg(any(test, feature = "test-support"))]
    lan: Option<Vec<LanBinding>>,
}

impl std::fmt::Debug for EndpointConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EndpointConfig")
            .field("endpoint_id", &self.secret_key.public())
            .field("mode", &self.mode)
            .field("local_port", &self.local_port)
            .field("bind_port", &self.bind_port)
            .field("relays", &self.relays)
            .finish()
    }
}

impl EndpointConfig {
    #[must_use]
    pub const fn new(secret_key: SecretKey, mode: EndpointMode) -> Self {
        Self {
            secret_key,
            mode,
            local_port: None,
            bind_port: None,
            relays: RelayChoice::Default,
            tls: RelayTls::PLATFORM,
            coarse_address_timestamps: None,
            dht: None,
            #[cfg(any(test, feature = "test-support"))]
            pkarr_relays: None,
            #[cfg(any(test, feature = "test-support"))]
            lan: None,
        }
    }

    /// Requests a stable loopback UDP port when binding in [`EndpointMode::LocalOnly`].
    #[must_use]
    pub const fn local_port(mut self, port: NonZeroU16) -> Self {
        self.local_port = Some(port);
        self
    }

    /// Pins the UDP port a [`EndpointMode::Public`] endpoint binds its IPv4
    /// and IPv6 sockets to, instead of a random port each bind, so a host
    /// opens one port in its firewall and its direct addresses survive a
    /// restart. The bind fails while the port is taken; only the IPv6
    /// socket, as in iroh's default, may fail to bind. [`EndpointMode::LocalOnly`]
    /// takes [`Self::local_port`] instead and ignores this;
    /// [`EndpointMode::RelayOnly`] binds its private-address sockets on it.
    #[must_use]
    pub const fn bind_port(mut self, port: NonZeroU16) -> Self {
        self.bind_port = Some(port);
        self
    }

    /// Chooses the relays [`EndpointMode::Public`] and [`EndpointMode::RelayOnly`]
    /// use (plan slice N1); [`EndpointMode::LocalOnly`] uses none whatever the
    /// choice. Address lookup on the operator's pkarr relays stays with
    /// custom relays, and their own pkarr relay, if any, joins it.
    #[must_use]
    pub fn relays(mut self, relays: RelayChoice) -> Self {
        self.relays = relays;
        self
    }

    /// PRIV-5: whether an unchanged address record keeps its signed timestamp.
    /// The flag belongs to this endpoint's owning account, so two accounts in
    /// one process never share it.
    #[must_use]
    pub fn coarse_address_timestamps(mut self, coarse: Arc<AtomicBool>) -> Self {
        self.coarse_address_timestamps = Some(coarse);
        self
    }

    /// Publishes to and resolves on `node`, in place of the process's
    /// installed DHT node (`crate::dht::installed`), in a mode that uses the
    /// DHT (`crate::dht::allowed`).
    #[must_use]
    pub fn dht(mut self, node: std::sync::Arc<crate::dht::DhtNode>) -> Self {
        self.dht = Some(node);
        self
    }

    /// Trusts the self-signed certificates of the local test relays.
    #[cfg(test)]
    pub(crate) fn insecure_test_relays(mut self) -> Self {
        self.tls = RelayTls::insecure_for_tests();
        self
    }

    /// Binds a privacy-mode endpoint's direct sockets on `lan` alone, in place
    /// of the device's private interface addresses: a loopback address lets
    /// two test endpoints share a "LAN".
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn test_lan_bindings(mut self, lan: Vec<LanBinding>) -> Self {
        self.lan = Some(lan);
        self
    }

    /// Looks addresses up on the local test pkarr relays at `relays`, none
    /// for an empty list: a test then reaches no service off this machine.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn test_pkarr_relays(mut self, relays: Vec<Url>) -> Self {
        self.pkarr_relays = Some(relays);
        self
    }

    /// The pkarr relays the public modes publish to and look addresses up
    /// on: the bundled ones (a test's own in tests), then the relay choice's
    /// pkarr relay where it is another.
    fn pkarr_relays(&self) -> Vec<Url> {
        #[cfg(any(test, feature = "test-support"))]
        let mut relays = self
            .pkarr_relays
            .clone()
            .unwrap_or_else(bundled_pkarr_relays);
        #[cfg(not(any(test, feature = "test-support")))]
        let mut relays = bundled_pkarr_relays();
        if let Some(extra) = self.relays.pkarr()
            && !relays.contains(extra)
        {
            relays.push(extra.clone());
        }
        relays
    }

    #[must_use]
    pub fn endpoint_id(&self) -> iroh::EndpointId {
        self.secret_key.public()
    }

    /// The relay mode the bind sets, if any; without one the endpoint binds
    /// no relay.
    fn relay_mode(&self) -> Option<RelayMode> {
        // Test-only: the bot swarm's direct path mode binds no relay (`swarm_hooks`).
        #[cfg(feature = "swarm-hooks")]
        if !crate::swarm_hooks::relays_allowed() {
            return None;
        }
        match self.mode {
            EndpointMode::Public | EndpointMode::RelayOnly => self.relays.relay_mode(),
            EndpointMode::LocalOnly => None,
        }
    }

    /// Binds without silently replacing the caller-owned stable endpoint key.
    pub async fn bind(self) -> Result<Endpoint, BindError> {
        // Test-only: the bot swarm's path modes (`swarm_hooks`). Relay binds a public endpoint
        // as a relay-only one (and no local-network socket, below); direct binds a relay-only
        // one as a public one, with no relay.
        let mut this = self;
        this.mode = this.mode.bound();
        this.bind_with_discovery(DiscoveryMode::Published).await
    }

    async fn bind_with_discovery(self, discovery: DiscoveryMode) -> Result<Endpoint, BindError> {
        let observer = crate::connection_observer::ConnectionObserverHook::new();
        let relay_mode = self.relay_mode();
        #[cfg(any(test, feature = "test-support"))]
        let local_network = local_tests::current();
        #[cfg(any(test, feature = "test-support"))]
        let relay_mode = local_network.as_ref().map_or(relay_mode, |network| {
            if self.mode == EndpointMode::LocalOnly {
                None
            } else {
                network.relay_mode(&self.relays)
            }
        });
        let pkarr_relays = self.pkarr_relays();
        #[cfg(any(test, feature = "test-support"))]
        let pkarr_relays = if local_network.is_some() {
            Vec::new()
        } else {
            pkarr_relays
        };
        let dht = crate::dht::allowed(self.mode)
            .then(|| self.dht.clone().or_else(crate::dht::installed))
            .flatten();
        #[cfg(any(test, feature = "test-support"))]
        let dht = if local_network.is_some() { None } else { dht };
        let local = self.secret_key.public();
        let lan = if self.mode == EndpointMode::RelayOnly {
            #[cfg(any(test, feature = "test-support"))]
            let lan = match self.lan.clone() {
                Some(lan) => lan,
                None => private_lan::current_lan_bindings()
                    .await
                    .into_iter()
                    .collect(),
            };
            #[cfg(not(any(test, feature = "test-support")))]
            let lan: Vec<LanBinding> = private_lan::current_lan_bindings()
                .await
                .into_iter()
                .collect();
            // Test-only: the bot swarm's peers on other networks (`swarm_hooks`).
            #[cfg(feature = "swarm-hooks")]
            let lan = if crate::swarm_hooks::private_lan_off()
                || crate::swarm_hooks::path_mode() == crate::swarm_hooks::PathMode::Relay
            {
                Vec::new()
            } else {
                lan
            };
            lan
        } else {
            Vec::new()
        };
        let lookup = AddressLookupConfig {
            local,
            pkarr_relays,
            // The map the endpoint binds on itself: its clones share one map,
            // so the hint follows a fallback's changes to it.
            home_relays: match &relay_mode {
                Some(RelayMode::Custom(map)) => Some(map.clone()),
                _ => None,
            },
            coarse_address_timestamps: self.coarse_address_timestamps,
            // R7-1: privacy mode sends nothing to the DHT.
            dht,
        };
        let builder = match self.mode {
            EndpointMode::Public => pin_ip_port(
                discovery
                    .apply_lookup(lookup, Endpoint::builder(presets::Minimal))
                    .secret_key(self.secret_key)
                    .transport_config(hub_transport_config()),
                self.bind_port,
            ),
            EndpointMode::RelayOnly => private_lan_sockets(
                discovery
                    .apply_lookup(lookup, Endpoint::builder(presets::Minimal))
                    .secret_key(self.secret_key)
                    .transport_config(hub_transport_config())
                    .addr_filter(AddrFilter::relay_only())
                    .portmapper_config(portmapper_for(self.mode))
                    .clear_ip_transports(),
                lan,
                self.bind_port,
            ),
            // Loopback only: no gateway port mapping either, whose external address a
            // loopback socket could never use.
            EndpointMode::LocalOnly => Endpoint::builder(presets::Minimal)
                .secret_key(self.secret_key)
                .transport_config(hub_transport_config())
                .portmapper_config(portmapper_for(self.mode))
                .clear_ip_transports()
                .bind_addr((
                    Ipv4Addr::LOCALHOST,
                    self.local_port.map_or(0, NonZeroU16::get),
                ))
                .expect("the static loopback bind address is valid"),
        };
        #[cfg(any(test, feature = "test-support"))]
        let builder = if local_network.is_some() || self.pkarr_relays.is_some() {
            builder.portmapper_config(PortmapperConfig::Disabled)
        } else {
            builder
        };
        // R7-4: this bind's own relay policy, beside any other bind's of the same id, from
        // before the endpoint runs until it closes; a failed bind drops it. Privacy mode
        // trusts its own map, shared with the endpoint as above.
        let policy = crate::relays::trusted::install(
            local,
            trusted_relay_map(self.mode, &relay_mode),
            &self.relays,
        );
        let builder = with_relay_mode(self.tls.apply(builder), relay_mode).hooks(observer.clone());
        // Test-only: the bot swarm's partition (`swarm_hooks`), refusing nobody
        // until the swarm names peers.
        #[cfg(feature = "swarm-hooks")]
        let builder = builder.hooks(crate::swarm_hooks::DenyHook);
        #[cfg(target_os = "android")]
        let builder = builder.dns_resolver(crate::android_dns::resolver());
        let endpoint = builder.bind().await?;
        #[cfg(feature = "swarm-hooks")]
        crate::swarm_hooks::install_endpoint_hints(&endpoint, self.mode);
        observer.register(endpoint.id());
        // A fresh bind is a restart of this endpoint: it keeps no refusals (D7).
        crate::peer_protocol::forget_local_endpoint(endpoint.id());
        crate::relays::unreachable::forget_endpoint(endpoint.id());
        policy.hold_until_closed(&endpoint);
        Ok(endpoint)
    }
}

/// Waits until `endpoint`, bound in `mode`, has a route a code or ticket
/// naming it can carry for a peer to dial back. From another network that is
/// a connected home relay, waited for at most `relay_wait` on iroh's
/// home-relay status ([`Endpoint::online`]): iroh picks the home relay in its
/// first network report after the bind and only then connects, so an address
/// read straight after a bind names none. Without one a
/// [`EndpointMode::Public`] endpoint still has its direct addresses, which a
/// peer on the same network dials; a [`EndpointMode::LocalOnly`] one uses no
/// relay and is not waited for; a [`EndpointMode::RelayOnly`] one has
/// nothing a code could name and gets [`EndpointNotReachable`], as does any
/// endpoint without a direct address.
pub async fn wait_until_reachable(
    endpoint: &Endpoint,
    mode: EndpointMode,
    relay_wait: Duration,
) -> Result<(), EndpointNotReachable> {
    let relay_connected = match mode {
        EndpointMode::Public | EndpointMode::RelayOnly => {
            tokio::time::timeout(relay_wait, endpoint.online())
                .await
                .is_ok()
        }
        EndpointMode::LocalOnly => false,
    };
    let direct = mode != EndpointMode::RelayOnly && endpoint.addr().ip_addrs().next().is_some();
    if relay_connected || direct {
        Ok(())
    } else {
        Err(EndpointNotReachable)
    }
}

/// [`wait_until_reachable`] for a short, attended endpoint (pairing,
/// recovery), which runs no last-resort monitor (Wave R3): when no home relay
/// connects within `relay_wait`, the `last_resort` relays join its map and it
/// waits once more, so the code it hands out still names a relay. An empty
/// `last_resort`, or a mode that takes none ([`crate::relays::last_resort_allowed`]:
/// privacy mode never uses n0's relays), waits as [`wait_until_reachable`] alone, and
/// without a relay of its own it gets [`EndpointNotReachable`].
pub async fn wait_until_reachable_or_last_resort(
    endpoint: &Endpoint,
    mode: EndpointMode,
    relay_wait: Duration,
    last_resort: &RelayMap,
) -> Result<(), EndpointNotReachable> {
    if !crate::relays::last_resort_allowed(mode) || last_resort.is_empty() {
        return wait_until_reachable(endpoint, mode, relay_wait).await;
    }
    if tokio::time::timeout(relay_wait, endpoint.online())
        .await
        .is_ok()
    {
        return Ok(());
    }
    #[cfg(feature = "swarm-hooks")]
    if !crate::swarm_hooks::relays_allowed() {
        return wait_until_reachable(endpoint, mode, relay_wait).await;
    }
    for config in last_resort.relays::<Vec<_>>() {
        endpoint.insert_relay(config.url.clone(), config).await;
    }
    wait_until_reachable(endpoint, mode, relay_wait).await
}

/// [`wait_until_reachable`] found no route a peer could dial the endpoint
/// by: its home relay did not connect in time and it has no direct address
/// to fall back on. The network may simply not be up yet; asking again
/// later, with the same or a new endpoint, can succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the endpoint has no route a peer could dial yet")]
pub struct EndpointNotReachable;

/// How the public modes find a peer that a dial names by its endpoint id
/// alone, and publish where this endpoint is: on the operator's services
/// and nowhere else. What `presets::N0` adds over `presets::Minimal`, n0's
/// pkarr relay and its DNS lookup of `dns.iroh.link`, is left out.
struct AddressLookupConfig {
    /// The endpoint the lookups run for: what it must not send through
    /// (`crate::relays::unreachable`) leaves their answers.
    local: EndpointId,
    /// The pkarr relays the endpoint publishes its address record to and
    /// looks peers' records up on. A record names the home relay alone, never
    /// an IP address, and goes out at the relay's turns for this process
    /// ([`paced_pkarr`]): the latest one when the home relay changes, and
    /// again every [`ADDRESS_RECORD_REPUBLISH_EVERY`].
    pkarr_relays: Vec<Url>,
    /// The relays the endpoint uses itself, where a peer most likely homes
    /// ([`HomeRelayHint`]).
    home_relays: Option<RelayMap>,
    /// The account's PRIV-5 flag, shared with its endpoint publisher.
    coarse_address_timestamps: Option<Arc<AtomicBool>>,
    /// The process's DHT node, when the app installed one (`crate::dht`) and
    /// the mode allows it (`crate::dht::allowed`): the same record goes there
    /// too. A lookup asks it only for a peer no pkarr relay returned a record
    /// for in the last minute ([`dht_lookup`]).
    dht: Option<std::sync::Arc<crate::dht::DhtNode>>,
}

impl AddressLookupConfig {
    fn apply(self, mut builder: Builder) -> Builder {
        let found = PkarrFound::default();
        for relay in self.pkarr_relays {
            builder = builder
                .address_lookup(paced_pkarr::PacedPkarrPublisherBuilder {
                    relay: relay.clone(),
                    coarse_address_timestamps: self.coarse_address_timestamps.clone(),
                })
                .address_lookup(ReachableLookupBuilder {
                    inner: PkarrResolver::builder(relay),
                    found: found.clone(),
                });
        }
        if let Some(relays) = self.home_relays {
            builder = builder.address_lookup(HomeRelayHint {
                local: self.local,
                relays,
            });
        }
        if let Some(node) = self.dht {
            builder = builder.address_lookup(dht_lookup::DhtLookupBuilder {
                node,
                found: found.clone(),
            });
        }
        builder
    }
}

/// Address lookup that answers every endpoint id at once with the relays
/// this endpoint uses itself. Nearly every device keeps the build's default
/// relays, the operator's own, and a group that runs its own relays sets
/// them all alike, so a peer most likely homes there: a dial that names a
/// bare endpoint id goes out over them at once instead of waiting for the
/// pkarr lookup. That lookup still runs beside it and adds the peer's real
/// home relay where it differs, so it is only the fallback: a pkarr relay
/// slow to take records (its limit on writes from one address, which many
/// devices behind one address share) or down delays no dial to a peer on
/// the same relays. It reads the endpoint's relay map at each lookup, so
/// while the default relays stand in for custom ones that are down
/// (`crate::relays::spawn_relay_fallback`), it names those.
#[derive(Debug)]
struct HomeRelayHint {
    local: EndpointId,
    relays: RelayMap,
}

/// The provenance a [`HomeRelayHint`] answer carries in iroh's path sources.
const HOME_RELAY_HINT: &str = "hub-home-relay";

impl AddressLookup for HomeRelayHint {
    fn resolve(
        &self,
        endpoint_id: EndpointId,
    ) -> Option<BoxStream<Result<AddressLookupItem, AddressLookupError>>> {
        let mut relays = self.relays.urls::<Vec<RelayUrl>>();
        relays.retain(|relay| !crate::relays::unreachable::is_unreachable(self.local, relay));
        if relays.is_empty() {
            return None;
        }
        let info = relays
            .into_iter()
            .fold(EndpointInfo::new(endpoint_id), |info, relay| {
                info.with_relay_url(relay)
            });
        let item = AddressLookupItem::new(info, HOME_RELAY_HINT, None);
        Some(Box::pin(n0_future::stream::once(Ok(item))))
    }
}

/// `inner`'s answers without the relays `local` must not send through
/// (`crate::relays::unreachable`): a peer's record that still names one of
/// them, an offline peer's above all, adds no path over it.
#[derive(Debug)]
struct ReachableLookup<T> {
    local: EndpointId,
    found: PkarrFound,
    inner: T,
}

/// Builds a [`ReachableLookup`] around what the inner builder makes.
#[derive(Debug)]
struct ReachableLookupBuilder<B> {
    inner: B,
    found: PkarrFound,
}

impl<B: AddressLookupBuilder> AddressLookupBuilder for ReachableLookupBuilder<B> {
    fn into_address_lookup(
        self,
        endpoint: &Endpoint,
    ) -> Result<impl AddressLookup, AddressLookupBuilderError> {
        Ok(ReachableLookup {
            local: endpoint.id(),
            found: self.found,
            inner: self.inner.into_address_lookup(endpoint)?,
        })
    }
}

impl<T: AddressLookup> AddressLookup for ReachableLookup<T> {
    fn publish(&self, data: &iroh::address_lookup::EndpointData) {
        self.inner.publish(data);
    }

    fn resolve(
        &self,
        endpoint_id: EndpointId,
    ) -> Option<BoxStream<Result<AddressLookupItem, AddressLookupError>>> {
        let local = self.local;
        let found = self.found.clone();
        let answers = self.inner.resolve(endpoint_id)?;
        Some(Box::pin(n0_future::StreamExt::map(
            answers,
            move |answer| {
                answer.map(|item| {
                    // The record counts as found before its relays are
                    // filtered below. Accepted trade-off: a record whose every
                    // relay is dead still keeps the DHT quiet for a minute; it
                    // is better than naming the peer's id to strangers again.
                    found.note(endpoint_id, std::time::Instant::now());
                    reachable_item(local, &item)
                })
            },
        )))
    }
}

/// `item` without the relays `local` must not send through.
fn reachable_item(local: EndpointId, item: &AddressLookupItem) -> AddressLookupItem {
    let addr = crate::relays::unreachable::reachable_addr(local, item.to_endpoint_addr());
    let info = EndpointInfo::from(addr).with_user_data(item.user_data());
    AddressLookupItem::new(info, item.provenance(), item.last_updated())
}

fn with_relay_mode(builder: Builder, relay_mode: Option<RelayMode>) -> Builder {
    match relay_mode {
        Some(relay_mode) => builder.relay_mode(relay_mode),
        None => builder,
    }
}

/// `builder` with its IPv4 and IPv6 sockets bound to `port` on every
/// address, in place of the random ports it binds by default; unchanged
/// without a port. The IPv4 socket is required, so a taken port fails the
/// bind and never falls back to a random one; the IPv6 socket, as in iroh's
/// default, may fail to bind on a host without IPv6.
/// Whether `mode` asks the gateway for a port mapping: only the public mode, whose external
/// address may go to peers. Privacy mode never learns one (`private_lan`), and loopback has
/// no use for one.
fn portmapper_for(mode: EndpointMode) -> PortmapperConfig {
    match mode {
        EndpointMode::Public => PortmapperConfig::default(),
        EndpointMode::RelayOnly | EndpointMode::LocalOnly => PortmapperConfig::Disabled,
    }
}

/// Privacy mode's direct sockets (`private_lan`): one on each of `lan`, none a default route,
/// on `port` when pinned. A socket that fails to bind is left out.
fn private_lan_sockets(
    builder: Builder,
    lan: Vec<LanBinding>,
    port: Option<NonZeroU16>,
) -> Builder {
    let port = port.map_or(0, NonZeroU16::get);
    lan.into_iter().fold(builder, |builder, binding| {
        builder
            .bind_addr_with_opts(
                match binding.address {
                    IpAddr::V4(address) => SocketAddr::V4(SocketAddrV4::new(address, port)),
                    IpAddr::V6(address) => {
                        SocketAddr::V6(SocketAddrV6::new(address, port, 0, binding.scope_id))
                    }
                },
                BindOpts::default()
                    .set_prefix_len(binding.prefix_len)
                    .set_is_default_route(false)
                    .set_is_required(false),
            )
            .expect("a private LAN binding is a unicast address with a valid prefix and no default route")
    })
}

fn pin_ip_port(builder: Builder, port: Option<NonZeroU16>) -> Builder {
    let Some(port) = port else {
        return builder;
    };
    builder
        .bind_addr((Ipv4Addr::UNSPECIFIED, port.get()))
        .expect("the static IPv4 bind address is valid")
        .bind_addr_with_opts(
            (Ipv6Addr::UNSPECIFIED, port.get()),
            BindOpts::default().set_is_required(false),
        )
        .expect("the static IPv6 bind address is valid")
}

/// Test round 1, T16: the TLS client configuration for a plain HTTPS fetch
/// outside iroh (the desktop's link image fetch), trusting the roots an
/// endpoint bound here trusts for its relays, under iroh's own crypto
/// provider: nothing installs a process-wide default provider, so an HTTP
/// client must be handed its configuration. The value is a
/// `rustls::ClientConfig` for `reqwest::ClientBuilder::tls_backend_preconfigured`,
/// which takes it as `impl Any`, so neither this crate nor its caller names
/// rustls.
pub fn web_tls_client_config() -> std::io::Result<impl std::any::Any + Send + Sync> {
    iroh::tls::CaTlsConfig::default().client_config(iroh::tls::default_provider())
}

pub fn endpoint_addr_from_hints<const DIRECTS: usize, const RELAYS: usize>(
    endpoint_id: CoreEndpointId,
    direct_addresses: &BoundedVec<BoundedString<DIRECT_ADDRESS_STRING_BYTES>, DIRECTS>,
    relay_urls: &BoundedVec<BoundedString<RELAY_URL_BYTES>, RELAYS>,
) -> Result<iroh::EndpointAddr, EndpointHintError> {
    let id = iroh::EndpointId::from_bytes(endpoint_id.as_bytes())
        .map_err(|_| EndpointHintError::InvalidEndpointId)?;
    let mut address = iroh::EndpointAddr::new(id);
    for direct in direct_addresses.as_slice() {
        address = address.with_ip_addr(
            direct
                .as_str()
                .parse::<SocketAddr>()
                .map_err(|_| EndpointHintError::InvalidDirectAddress)?,
        );
    }
    for relay in relay_urls.as_slice() {
        address = address.with_relay_url(
            relay
                .as_str()
                .parse::<iroh::RelayUrl>()
                .map_err(|_| EndpointHintError::InvalidRelayUrl)?,
        );
    }
    Ok(address)
}

pub fn endpoint_addr_from_id(
    endpoint_id: CoreEndpointId,
) -> Result<iroh::EndpointAddr, EndpointHintError> {
    let id = iroh::EndpointId::from_bytes(endpoint_id.as_bytes())
        .map_err(|_| EndpointHintError::InvalidEndpointId)?;
    Ok(iroh::EndpointAddr::new(id))
}

pub fn endpoint_addr_from_device_route(
    endpoint_id: CoreEndpointId,
    route: Option<&DeviceRouteEnvelope>,
) -> Result<iroh::EndpointAddr, EndpointHintError> {
    let mut address = endpoint_addr_from_id(endpoint_id)?;
    let Some(route) = route else {
        return Ok(address);
    };
    route
        .validate_shape()
        .map_err(|_| EndpointHintError::InvalidDeviceRoute)?;
    for direct in route.unsigned.direct_addresses.as_slice() {
        let socket = match direct {
            DirectRouteAddress::Ipv4 { octets, port } => {
                SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(*octets), *port))
            }
            DirectRouteAddress::Ipv6 { octets, port } => {
                SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::from(*octets), *port, 0, 0))
            }
        };
        address = address.with_ip_addr(socket);
    }
    for relay in route.unsigned.relay_urls.as_slice() {
        address = address.with_relay_url(
            relay
                .as_str()
                .parse::<iroh::RelayUrl>()
                .map_err(|_| EndpointHintError::InvalidRelayUrl)?,
        );
    }
    Ok(address)
}

#[derive(Debug, thiserror::Error)]
pub enum EndpointHintError {
    #[error("Iroh endpoint id hint is invalid")]
    InvalidEndpointId,
    #[error("Iroh direct address hint is invalid")]
    InvalidDirectAddress,
    #[error("Iroh relay URL hint is invalid")]
    InvalidRelayUrl,
    #[error("device route hint is invalid")]
    InvalidDeviceRoute,
}

/// Every connection starts refusing unidirectional streams; a voice link or a
/// live-audio connection raises its own limit to `STREAM_MAX_UNI_STREAMS`
/// for a screen share's video frames (T13), and no other protocol does, each
/// only once its handshake authenticated the peer. BE-01: every connection
/// buffers at most `CONNECTION_RECEIVE_WINDOW_BYTES` unread, all its streams
/// together, until such a protocol raises it.
fn hub_transport_config() -> QuicTransportConfig {
    hub_transport_config_with_stream_window(TRANSPORT_STREAM_RECEIVE_WINDOW_BYTES)
}

/// The transport config a blob fetch dial uses (P7 4.6): the Hub default
/// with one stream's receive window raised to 7.5 MB, so one GET is not held
/// at 1.25 MB per round trip. The connection window stays 16 MiB.
pub fn blob_fetch_transport_config() -> QuicTransportConfig {
    hub_transport_config_with_stream_window(TRANSPORT_BLOB_FETCH_STREAM_RECEIVE_WINDOW_BYTES)
}

fn hub_transport_config_with_stream_window(stream_window: u32) -> QuicTransportConfig {
    QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(VarInt::from_u32(TRANSPORT_MAX_BIDI_STREAMS))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .stream_receive_window(VarInt::from_u32(stream_window))
        .receive_window(VarInt::from_u32(
            hub_core::limits::CONNECTION_RECEIVE_WINDOW_BYTES,
        ))
        .datagram_receive_buffer_size(Some(TRANSPORT_DATAGRAM_RECEIVE_BUFFER_BYTES))
        .datagram_send_buffer_size(TRANSPORT_DATAGRAM_SEND_BUFFER_BYTES)
        .max_idle_timeout(Some(
            TRANSPORT_IDLE_TIMEOUT
                .try_into()
                .expect("the static Hub idle timeout fits QUIC VarInt milliseconds"),
        ))
        .build()
}

mod dht_lookup;
#[cfg(test)]
mod lookup_tests;
mod paced_pkarr;
mod pkarr_found;
#[cfg(test)]
mod private_lan_tests;
#[cfg(test)]
mod rtt_bench_tests;

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use iroh::Watcher;

    use super::*;
    use crate::relays::CustomRelays;

    /// The relay path survives a network change for 30 s; the connection must not time
    /// out underneath it.
    #[test]
    fn the_idle_timeout_matches_irohs_relay_path_timeout() {
        assert_eq!(TRANSPORT_IDLE_TIMEOUT, Duration::from_secs(30));
    }

    fn custom_choice(url: &str) -> RelayChoice {
        RelayChoice::Custom(CustomRelays::parse(&[url]).unwrap())
    }

    #[test]
    fn only_public_and_relay_only_endpoints_take_custom_relays() {
        let custom = custom_choice("https://relay.example.org");
        let config = |mode| {
            EndpointConfig::new(SecretKey::from_bytes(&[0x43; 32]), mode).relays(custom.clone())
        };
        assert_eq!(config(EndpointMode::LocalOnly).relay_mode(), None);
        assert_eq!(
            config(EndpointMode::Public).relay_mode(),
            custom.relay_mode()
        );
        assert_eq!(
            config(EndpointMode::RelayOnly).relay_mode(),
            custom.relay_mode()
        );
        assert_eq!(
            EndpointConfig::new(SecretKey::from_bytes(&[0x43; 32]), EndpointMode::Public)
                .relay_mode(),
            Some(RelayMode::Custom(crate::relays::default_relay_map()))
        );
    }

    #[tokio::test]
    async fn local_only_endpoint_binds_without_relays_whatever_the_choice() {
        let endpoint =
            EndpointConfig::new(SecretKey::from_bytes(&[0x44; 32]), EndpointMode::LocalOnly)
                .relays(custom_choice("https://relay.example.org"))
                .bind()
                .await
                .unwrap();
        assert!(endpoint.addr().ip_addrs().any(|address| {
            matches!(address, SocketAddr::V4(address) if address.ip().is_loopback())
        }));
        assert_eq!(endpoint.addr().relay_urls().count(), 0);
        assert!(endpoint.home_relay_status().get().is_empty());
        // Its loopback address is its route: no relay is waited for.
        assert_eq!(
            tokio::time::timeout(
                Duration::from_secs(5),
                wait_until_reachable(&endpoint, EndpointMode::LocalOnly, Duration::from_secs(60)),
            )
            .await,
            Ok(Ok(()))
        );
        endpoint.close().await;
    }

    /// A relay URL nothing serves: a loopback port no socket holds right now.
    fn unserved_relay() -> RelayChoice {
        let port = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        custom_choice(&format!("https://127.0.0.1:{port}"))
    }

    /// Swarm chaos run 2026-10-14 (`hub_app`'s pairing start): a relay-only
    /// endpoint has no route until a home relay connects. While its only
    /// relay is one nothing serves it stays unreachable whatever the wait;
    /// once a relay it can reach joins its relay map, iroh makes that one
    /// its home relay and the wait ends as it connects.
    #[tokio::test]
    async fn a_relay_only_endpoint_is_reachable_once_its_home_relay_connects() {
        let (map, url, server) = iroh::test_utils::run_relay_server()
            .await
            .expect("start a local test relay");
        let endpoint =
            EndpointConfig::new(SecretKey::from_bytes(&[0x48; 32]), EndpointMode::RelayOnly)
                .relays(unserved_relay())
                .insecure_test_relays()
                .test_pkarr_relays(Vec::new())
                .bind()
                .await
                .unwrap();
        assert_eq!(
            wait_until_reachable(
                &endpoint,
                EndpointMode::RelayOnly,
                Duration::from_millis(300)
            )
            .await,
            Err(EndpointNotReachable)
        );
        assert_eq!(endpoint.addr().relay_urls().count(), 0);

        endpoint
            .insert_relay(url.clone(), map.get(&url).expect("the test relay's config"))
            .await;
        wait_until_reachable(&endpoint, EndpointMode::RelayOnly, Duration::from_secs(30))
            .await
            .expect("the reachable relay becomes the home relay in time");
        assert!(endpoint.addr().relay_urls().any(|relay| relay == &url));
        endpoint.close().await;
        server.shutdown().await.expect("stop the test relay");
    }

    /// A public endpoint whose relays nothing serves still has its direct
    /// addresses, which a peer on the same network dials: its wait for the
    /// home relay ends without one, and it is reachable.
    #[tokio::test]
    async fn a_public_endpoint_without_a_home_relay_is_reachable_by_its_direct_addresses() {
        let endpoint =
            EndpointConfig::new(SecretKey::from_bytes(&[0x49; 32]), EndpointMode::Public)
                .relays(unserved_relay())
                .test_pkarr_relays(Vec::new())
                .bind()
                .await
                .unwrap();
        assert_eq!(
            wait_until_reachable(&endpoint, EndpointMode::Public, Duration::from_millis(300)).await,
            Ok(())
        );
        assert_eq!(endpoint.addr().relay_urls().count(), 0);
        assert!(endpoint.addr().ip_addrs().next().is_some());
        endpoint.close().await;
    }

    /// R7-4 (owner decision 2026-10-30): a short, attended endpoint (pairing, recovery) in
    /// privacy mode never takes the last resort: with no relay of its own reachable it is
    /// not reachable, and the last resort stays out of its map. A public one still takes
    /// it. An unserved stand-in takes n0's place, so nothing here reaches n0.
    #[tokio::test]
    async fn a_privacy_pairing_endpoint_never_takes_the_last_resort() {
        let stand_in: RelayUrl = "https://last-resort.invalid".parse().unwrap();
        let last_resort = RelayMap::from_iter([stand_in.clone()]);
        let bind = |key: u8, mode| {
            EndpointConfig::new(SecretKey::from_bytes(&[key; 32]), mode)
                .relays(unserved_relay())
                .test_pkarr_relays(Vec::new())
                .bind()
        };
        let wait = Duration::from_millis(300);
        let private = bind(0x3d, EndpointMode::RelayOnly).await.unwrap();
        assert_eq!(
            wait_until_reachable_or_last_resort(
                &private,
                EndpointMode::RelayOnly,
                wait,
                &last_resort
            )
            .await,
            Err(EndpointNotReachable)
        );
        assert!(private.remove_relay(&stand_in).await.is_none());
        let public = bind(0x3e, EndpointMode::Public).await.unwrap();
        assert_eq!(
            wait_until_reachable_or_last_resort(&public, EndpointMode::Public, wait, &last_resort)
                .await,
            Ok(())
        );
        assert!(public.remove_relay(&stand_in).await.is_some());
        private.close().await;
        public.close().await;
    }

    #[tokio::test]
    async fn a_custom_relay_choice_becomes_the_home_relay() {
        let (_map, url, server) = iroh::test_utils::run_relay_server()
            .await
            .expect("start a local test relay");
        let endpoint =
            EndpointConfig::new(SecretKey::from_bytes(&[0x45; 32]), EndpointMode::RelayOnly)
                .relays(custom_choice(url.as_str()))
                .insecure_test_relays()
                .test_pkarr_relays(Vec::new())
                .bind()
                .await
                .unwrap();
        tokio::time::timeout(Duration::from_secs(30), endpoint.online())
            .await
            .expect("the custom relay becomes the home relay in time");
        assert!(
            endpoint
                .home_relay_status()
                .get()
                .iter()
                .any(|status| status.url() == &url && status.is_connected())
        );
        endpoint.close().await;
        server.shutdown().await.expect("stop the test relay");
    }

    /// Waits until `condition` holds: a closed endpoint's relay policy goes on a task.
    async fn until(condition: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !condition() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the closed bind's relay policy goes in time");
    }

    /// R7-4: while binds of one endpoint id run in privacy mode and in another, bound in
    /// either order, a relay only a peer names leaves every dial of the id. Each bind's
    /// policy goes with its own close: the other mode's then trusts every relay again, the
    /// privacy one keeps its own, and with both closed the id trusts no relay.
    #[tokio::test]
    async fn a_same_id_bind_in_another_mode_never_opens_a_privacy_endpoints_relays() {
        use crate::relays::{trusted::is_trusted, unreachable::reachable_addr};
        let secret = SecretKey::from_bytes(&[0x4f; 32]);
        let local = secret.public();
        let choice = unserved_relay();
        let own = choice.preferred_urls()[0].clone();
        let bind = |mode| {
            EndpointConfig::new(secret.clone(), mode)
                .relays(choice.clone())
                .test_pkarr_relays(Vec::new())
                .bind()
        };
        let route = iroh::EndpointAddr::new(SecretKey::from_bytes(&[0x8a; 32]).public())
            .with_relay_url("https://peer-chosen.example.org".parse().unwrap());
        let peer_relay_kept = || reachable_addr(local, route.clone()).relay_urls().count() == 1;
        for privacy_first in [true, false] {
            let (private, public) = if privacy_first {
                let private = bind(EndpointMode::RelayOnly).await.unwrap();
                (private, bind(EndpointMode::Public).await.unwrap())
            } else {
                let public = bind(EndpointMode::Public).await.unwrap();
                (bind(EndpointMode::RelayOnly).await.unwrap(), public)
            };
            assert!(crate::relays::names_only_untrusted_relays(local, &route));
            assert!(!peer_relay_kept());
            if privacy_first {
                private.close().await;
                until(peer_relay_kept).await;
                public.close().await;
            } else {
                public.close().await;
                assert!(!peer_relay_kept() && is_trusted(local, &own));
                private.close().await;
            }
            until(|| !is_trusted(local, &own)).await;
        }
    }

    #[tokio::test]
    async fn local_only_endpoint_rebinds_same_port_after_shutdown() {
        let secret = SecretKey::from_bytes(&[0x41; 32]);
        let endpoint = EndpointConfig::new(secret.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        let port = endpoint
            .addr()
            .ip_addrs()
            .find_map(|address| match address {
                SocketAddr::V4(address) if address.ip().is_loopback() => Some(address.port()),
                _ => None,
            })
            .unwrap();
        endpoint.close().await;
        drop(endpoint);

        // The closed endpoint's socket can still hold the port here: iroh
        // releases its UDP sockets only when the last endpoint clone drops,
        // and netwatch then closes each one on tokio's blocking pool without
        // waiting. Under full CPU load the immediate rebind lost that race with
        // AddrInUse, so retry AddrInUse alone, every 20 ms for about two
        // seconds at most, as `hub-app`'s pinned-port rebind does; a port the
        // closed endpoint never releases still fails.
        let mut retries = 0;
        let rebound = loop {
            let bind = EndpointConfig::new(secret.clone(), EndpointMode::LocalOnly)
                .local_port(NonZeroU16::new(port).unwrap())
                .bind()
                .await;
            match bind {
                Err(BindError::Sockets { source, .. })
                    if source.kind() == ErrorKind::AddrInUse && retries < 100 =>
                {
                    retries += 1;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                bind => break bind.unwrap(),
            }
        };
        assert!(rebound.addr().ip_addrs().any(|address| {
            matches!(address, SocketAddr::V4(address) if address.ip() == &Ipv4Addr::LOCALHOST && address.port() == port)
        }));
        rebound.close().await;
    }

    #[tokio::test]
    async fn occupied_local_port_fails_without_random_fallback() {
        let occupied = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = occupied.local_addr().unwrap().port();

        let result =
            EndpointConfig::new(SecretKey::from_bytes(&[0x42; 32]), EndpointMode::LocalOnly)
                .local_port(NonZeroU16::new(port).unwrap())
                .bind()
                .await;
        assert!(result.is_err());
    }

    /// A UDP port no socket holds at the moment.
    fn free_udp_port() -> u16 {
        let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        socket.local_addr().unwrap().port()
    }

    #[tokio::test]
    async fn a_public_endpoint_binds_its_ip_sockets_to_the_requested_port() {
        let port = free_udp_port();
        let config = EndpointConfig::new(SecretKey::from_bytes(&[0x46; 32]), EndpointMode::Public)
            .bind_port(NonZeroU16::new(port).unwrap())
            .relays(unserved_relay())
            .test_pkarr_relays(Vec::new());
        let endpoint = config.bind().await.unwrap();
        let sockets = endpoint.bound_sockets();
        assert!(
            sockets.contains(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))),
            "{sockets:?}"
        );
        // The IPv6 socket, where the host has IPv6, takes the same port.
        assert!(
            sockets.iter().all(|socket| socket.port() == port),
            "{sockets:?}"
        );
        endpoint.close().await;
    }

    #[tokio::test]
    async fn an_occupied_bind_port_fails_without_random_fallback() {
        let occupied = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = occupied.local_addr().unwrap().port();

        let config = EndpointConfig::new(SecretKey::from_bytes(&[0x47; 32]), EndpointMode::Public)
            .bind_port(NonZeroU16::new(port).unwrap())
            .relays(unserved_relay())
            .test_pkarr_relays(Vec::new());
        assert!(matches!(
            config.bind().await,
            Err(BindError::Sockets { source, .. }) if source.kind() == ErrorKind::AddrInUse
        ));
    }
}
