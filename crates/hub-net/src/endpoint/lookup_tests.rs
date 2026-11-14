//! The public modes' address lookup: on the operator's pkarr relay and no
//! other service, and needed only toward a peer on other relays. A pkarr
//! relay on loopback ([`LocalPkarrRelay`]) stands in for the operator's and
//! local test relays for its relays, so nothing here reaches a service
//! outside this machine.

use iroh::{EndpointAddr, RelayUrl, test_utils::run_relay_server};
use tokio::task::JoinHandle;

use super::*;
use crate::{local_pkarr::LocalPkarrRelay, relays::CustomRelays};

const LOOKUP_TEST_ALPN: &[u8] = b"hub-test/lookup";
const TEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The address record of `id` once `pkarr` holds one naming the home relay
/// `relay`.
async fn record_naming(pkarr: &LocalPkarrRelay, id: EndpointId, relay: &RelayUrl) -> EndpointInfo {
    let names_relay = |packet: &iroh_dns::pkarr::SignedPacket| {
        EndpointInfo::from_pkarr_signed_packet(packet)
            .is_ok_and(|info| info.relay_urls().any(|url| url == relay))
    };
    let packet = tokio::time::timeout(TEST_TIMEOUT, pkarr.wait_for(&id, names_relay))
        .await
        .expect("the endpoint publishes its record in time");
    EndpointInfo::from_pkarr_signed_packet(&packet).expect("the record decodes")
}

/// An endpoint of `mode` keyed by `key`, on the local test relay `relay` and
/// looking addresses up on the pkarr relay at `pkarr` alone.
fn config(mode: EndpointMode, key: u8, relay: &RelayUrl, pkarr: &Url) -> EndpointConfig {
    EndpointConfig::new(SecretKey::from_bytes(&[key; 32]), mode)
        .relays(RelayChoice::Custom(
            CustomRelays::parse(&[relay.as_str()]).unwrap(),
        ))
        .insecure_test_relays()
        .test_pkarr_relays(vec![pkarr.clone()])
}

/// `dialer` connects to `listener`, which takes [`LOOKUP_TEST_ALPN`], naming
/// its bare endpoint id, and both see the other.
async fn dial_bare_id(dialer: &Endpoint, listener: &Endpoint) {
    listener.set_alpns(vec![LOOKUP_TEST_ALPN.to_vec()]);
    let server = listener.clone();
    let accepted: JoinHandle<iroh::endpoint::Connection> = tokio::spawn(async move {
        server
            .accept()
            .await
            .expect("the listener accepts")
            .await
            .expect("the incoming connection completes")
    });
    let connection = tokio::time::timeout(
        TEST_TIMEOUT,
        dialer.connect(EndpointAddr::new(listener.id()), LOOKUP_TEST_ALPN),
    )
    .await
    .expect("the dial finishes in time")
    .expect("the dialer finds the listener");
    assert_eq!(connection.remote_id(), listener.id());
    let accepted = tokio::time::timeout(TEST_TIMEOUT, accepted)
        .await
        .expect("the listener accepts in time")
        .unwrap();
    assert_eq!(accepted.remote_id(), dialer.id());
    connection.close(VarInt::from_u32(0), b"done");
}

/// The URL of a pkarr relay that is down: nothing listens on its port.
fn closed_pkarr_relay() -> Url {
    let port = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    format!("http://127.0.0.1:{port}/pkarr").parse().unwrap()
}

#[test]
fn the_public_modes_look_addresses_up_on_the_bundled_pkarr_relays() {
    for mode in [EndpointMode::Public, EndpointMode::RelayOnly] {
        let config = EndpointConfig::new(SecretKey::from_bytes(&[0x50; 32]), mode);
        assert_eq!(config.pkarr_relays(), bundled_pkarr_relays());
    }
}

/// A public endpoint has one publisher and one resolver, both on our pkarr
/// relay, and the hint of its own relays beside them, nothing else: no n0
/// pkarr relay and no DNS lookup of `dns.iroh.link`. Its record names its
/// home relay and no IP address.
#[tokio::test]
async fn a_public_endpoint_publishes_its_record_on_our_pkarr_relay_alone() {
    let (_map, relay, relay_server) = run_relay_server().await.expect("start a local test relay");
    let pkarr = LocalPkarrRelay::start().await.unwrap();
    let endpoint = config(EndpointMode::Public, 0x51, &relay, pkarr.url())
        .bind()
        .await
        .unwrap();

    let lookup = endpoint.address_lookup().unwrap();
    assert_eq!(lookup.len(), 3);
    let services = format!("{lookup:?}");
    assert!(!services.contains("iroh.link"), "{services}");
    assert!(services.contains("HomeRelayHint"), "{services}");

    let record = record_naming(&pkarr, endpoint.id(), &relay).await;
    assert_eq!(record.ip_addrs().count(), 0);
    endpoint.close().await;
    relay_server.shutdown().await.expect("stop the test relay");
}

/// Owner decision 2026-11-13: a privacy-mode endpoint binds IP sockets for
/// its local network, yet its published record names the home relay alone
/// and holds no IP address at all.
#[tokio::test]
async fn a_private_endpoint_binds_lan_sockets_but_publishes_no_ip_address() {
    let (_map, relay, relay_server) = run_relay_server().await.expect("start a local test relay");
    let pkarr = LocalPkarrRelay::start().await.unwrap();
    let endpoint = config(EndpointMode::RelayOnly, 0x54, &relay, pkarr.url())
        .bind()
        .await
        .unwrap();
    assert!(
        !endpoint.bound_sockets().is_empty(),
        "privacy mode keeps a socket for the local network"
    );
    let record = record_naming(&pkarr, endpoint.id(), &relay).await;
    assert_eq!(record.ip_addrs().count(), 0);
    endpoint.close().await;
    relay_server.shutdown().await.expect("stop the test relay");
}

/// A peer on other relays than the dialer's: the dialer's own relay, its
/// first guess, does not lead there, and only the peer's record on our
/// pkarr relay does. The dialer is a public endpoint: in privacy mode the
/// peer's relay is not one its user chose
/// (`a_privacy_dial_never_reaches_a_relay_the_peer_chose`).
#[tokio::test]
async fn a_bare_id_on_other_relays_is_found_through_our_pkarr_relay() {
    let (_map, theirs, their_server) = run_relay_server().await.expect("start a local test relay");
    let (_map, ours, our_server) = run_relay_server().await.expect("start a local test relay");
    let pkarr = LocalPkarrRelay::start().await.unwrap();
    let listener = config(EndpointMode::RelayOnly, 0x52, &theirs, pkarr.url())
        .bind()
        .await
        .unwrap();
    record_naming(&pkarr, listener.id(), &theirs).await;
    let dialer = config(EndpointMode::Public, 0x53, &ours, pkarr.url())
        .bind()
        .await
        .unwrap();

    dial_bare_id(&dialer, &listener).await;
    dialer.close().await;
    listener.close().await;
    their_server.shutdown().await.expect("stop the test relay");
    our_server.shutdown().await.expect("stop the test relay");
}

/// A peer on the dialer's own relays is found with the pkarr relay down:
/// the lookup there is only the fallback.
#[tokio::test]
async fn a_bare_id_on_the_same_relays_needs_no_pkarr_lookup() {
    let (_map, relay, relay_server) = run_relay_server().await.expect("start a local test relay");
    let down = closed_pkarr_relay();
    let listener = config(EndpointMode::RelayOnly, 0x54, &relay, &down)
        .bind()
        .await
        .unwrap();
    let dialer = config(EndpointMode::RelayOnly, 0x55, &relay, &down)
        .bind()
        .await
        .unwrap();
    tokio::time::timeout(TEST_TIMEOUT, listener.online())
        .await
        .expect("the listener reaches its home relay in time");

    dial_bare_id(&dialer, &listener).await;
    dialer.close().await;
    listener.close().await;
    relay_server.shutdown().await.expect("stop the test relay");
}

/// The record is published again only every
/// [`ADDRESS_RECORD_REPUBLISH_EVERY`] while it is unchanged, but a new home
/// relay goes out at once: the endpoint's relay moves, and the record naming
/// the new one reaches our pkarr relay long before the next republish.
#[tokio::test]
async fn a_new_home_relay_is_published_at_once() {
    let (_map, first, first_server) = run_relay_server().await.expect("start a local test relay");
    let (second_map, second, second_server) =
        run_relay_server().await.expect("start a local test relay");
    let pkarr = LocalPkarrRelay::start().await.unwrap();
    let endpoint = config(EndpointMode::RelayOnly, 0x56, &first, pkarr.url())
        .bind()
        .await
        .unwrap();
    record_naming(&pkarr, endpoint.id(), &first).await;

    let moved = tokio::time::Instant::now();
    endpoint
        .insert_relay(second.clone(), second_map.get(&second).unwrap())
        .await;
    endpoint.remove_relay(&first).await;
    let record = record_naming(&pkarr, endpoint.id(), &second).await;
    assert!(record.relay_urls().all(|url| url == &second));
    assert!(moved.elapsed() < TEST_TIMEOUT);
    assert!(TEST_TIMEOUT < ADDRESS_RECORD_REPUBLISH_EVERY);
    endpoint.close().await;
    first_server.shutdown().await.expect("stop the test relay");
    second_server.shutdown().await.expect("stop the test relay");
}

/// The custom relays' own pkarr relay (a server link's) joins the bundled
/// ones, once.
#[test]
fn a_custom_choices_pkarr_relay_joins_the_bundled_ones() {
    let ours: Url = "http://127.0.0.1:1/pkarr".parse().unwrap();
    let theirs: Url = "https://relay.example.org:8443/pkarr".parse().unwrap();
    let relays = |pkarr: &Url| {
        RelayChoice::Custom(
            CustomRelays::parse(&["https://relay.example.org"])
                .unwrap()
                .with_pkarr(Some(pkarr.clone())),
        )
    };
    let config = EndpointConfig::new(SecretKey::from_bytes(&[0x57; 32]), EndpointMode::Public)
        .relays(relays(&theirs))
        .test_pkarr_relays(vec![ours.clone()]);
    assert_eq!(config.pkarr_relays(), vec![ours.clone(), theirs]);
    let config = EndpointConfig::new(SecretKey::from_bytes(&[0x57; 32]), EndpointMode::Public)
        .relays(relays(&ours))
        .test_pkarr_relays(vec![ours.clone()]);
    assert_eq!(config.pkarr_relays(), vec![ours]);
}

/// A listener on a server link's relays publishes to both pkarr relays, and
/// a public dialer on other relays finds it through the link's pkarr relay
/// while the bundled one is down.
#[tokio::test]
async fn a_server_links_pkarr_relay_publishes_and_resolves_beside_ours() {
    let (_map, theirs, their_server) = run_relay_server().await.expect("start a local test relay");
    let (_map, ours, our_server) = run_relay_server().await.expect("start a local test relay");
    let bundled = LocalPkarrRelay::start().await.unwrap();
    let link_pkarr = LocalPkarrRelay::start().await.unwrap();
    let on_link = |key: u8, mode: EndpointMode, relay: &RelayUrl, bundled: &Url| {
        EndpointConfig::new(SecretKey::from_bytes(&[key; 32]), mode)
            .relays(RelayChoice::Custom(
                CustomRelays::parse(&[relay.as_str()])
                    .unwrap()
                    .with_pkarr(Some(link_pkarr.url().clone())),
            ))
            .insecure_test_relays()
            .test_pkarr_relays(vec![bundled.clone()])
    };
    let listener = on_link(0x58, EndpointMode::RelayOnly, &theirs, bundled.url())
        .bind()
        .await
        .unwrap();
    record_naming(&bundled, listener.id(), &theirs).await;
    record_naming(&link_pkarr, listener.id(), &theirs).await;

    let dialer = on_link(0x59, EndpointMode::Public, &ours, &closed_pkarr_relay())
        .bind()
        .await
        .unwrap();
    dial_bare_id(&dialer, &listener).await;
    dialer.close().await;
    listener.close().await;
    their_server.shutdown().await.expect("stop the test relay");
    our_server.shutdown().await.expect("stop the test relay");
}

/// The relays the endpoint's [`HomeRelayHint`] names for any peer.
async fn hinted_relays(endpoint: &Endpoint) -> Vec<RelayUrl> {
    let peer = SecretKey::from_bytes(&[0x5b; 32]).public();
    let mut answers = Box::pin(endpoint.address_lookup().unwrap().resolve(peer));
    loop {
        let answer = tokio::time::timeout(TEST_TIMEOUT, n0_future::StreamExt::next(&mut answers))
            .await
            .expect("an answer in time")
            .expect("the hint answers before the lookups end");
        if let Ok(Ok(item)) = answer
            && item.provenance() == HOME_RELAY_HINT
        {
            return item.endpoint_info().relay_urls().cloned().collect();
        }
    }
}

/// The hint of the endpoint's own relays reads its relay map at each lookup:
/// once the fallback swaps the relays (here by hand), it names the new ones.
#[tokio::test]
async fn the_home_relay_hint_follows_the_endpoints_relay_map() {
    let (_map, first, first_server) = run_relay_server().await.expect("start a local test relay");
    let (second_map, second, second_server) =
        run_relay_server().await.expect("start a local test relay");
    let endpoint = config(EndpointMode::RelayOnly, 0x5a, &first, &closed_pkarr_relay())
        .bind()
        .await
        .unwrap();
    assert_eq!(hinted_relays(&endpoint).await, vec![first.clone()]);

    endpoint
        .insert_relay(second.clone(), second_map.get(&second).unwrap())
        .await;
    endpoint.remove_relay(&first).await;
    assert_eq!(hinted_relays(&endpoint).await, vec![second]);
    endpoint.close().await;
    first_server.shutdown().await.expect("stop the test relay");
    second_server.shutdown().await.expect("stop the test relay");
}

/// A DHT node on the local test network `testnet`, on loopback.
fn test_dht_node(testnet: &mainline::Testnet) -> std::sync::Arc<crate::dht::DhtNode> {
    std::sync::Arc::new(
        crate::dht::DhtNode::start(&crate::dht::DhtSettings {
            bootstrap: Some(testnet.bootstrap.clone()),
            node_cache: None,
            bind_address: Some(Ipv4Addr::LOCALHOST),
        })
        .unwrap(),
    )
}

/// Wave R1: with every pkarr relay down, a dialer on other relays finds a
/// listener through the DHT (a local test network), where the listener put
/// its record.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bare_id_is_found_through_the_dht_while_pkarr_is_down() {
    let testnet = mainline::Testnet::builder(8)
        .bind_address(Ipv4Addr::LOCALHOST)
        .build()
        .unwrap();
    let node = || test_dht_node(&testnet);
    let (_map, theirs, their_server) = run_relay_server().await.expect("start a local test relay");
    let (_map, ours, our_server) = run_relay_server().await.expect("start a local test relay");
    let down = closed_pkarr_relay();
    let listener = config(EndpointMode::Public, 0x5c, &theirs, &down)
        .dht(node())
        .bind()
        .await
        .unwrap();
    tokio::time::timeout(TEST_TIMEOUT, listener.online())
        .await
        .expect("the listener reaches its home relay in time");
    // The listener's record reaches the DHT first.
    let reader = node();
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    loop {
        if reader.get(&listener.id()).await.ok().flatten().is_some() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the record reaches the DHT in time"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let dialer = config(EndpointMode::Public, 0x5d, &ours, &down)
        .dht(node())
        .bind()
        .await
        .unwrap();

    dial_bare_id(&dialer, &listener).await;
    dialer.close().await;
    listener.close().await;
    their_server.shutdown().await.expect("stop the test relay");
    our_server.shutdown().await.expect("stop the test relay");
}

/// Wave R1: a peer a pkarr relay returned a record for lately is not named to the DHT,
/// which would be strangers learning its endpoint id from the dialer's address.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_peer_found_on_pkarr_is_not_asked_of_the_dht() {
    let testnet = mainline::Testnet::builder(8)
        .bind_address(Ipv4Addr::LOCALHOST)
        .build()
        .unwrap();
    let (_map, relay, relay_server) = run_relay_server().await.expect("start a local test relay");
    let listener = config(EndpointMode::Public, 0x5e, &relay, &closed_pkarr_relay())
        .dht(test_dht_node(&testnet))
        .bind()
        .await
        .unwrap();
    tokio::time::timeout(TEST_TIMEOUT, listener.online())
        .await
        .expect("the listener reaches its home relay in time");
    let reader = test_dht_node(&testnet);
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    while reader.get(&listener.id()).await.ok().flatten().is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the record reaches the DHT in time"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let found = PkarrFound::default();
    found.note(listener.id(), std::time::Instant::now());
    let known = dht_lookup::DhtLookup::new(
        SecretKey::from_bytes(&[0x5f; 32]),
        test_dht_node(&testnet),
        found,
    );
    let mut answers = known.resolve(listener.id()).unwrap();
    let answer = n0_future::StreamExt::next(&mut answers).await.unwrap();
    assert!(
        answer.is_err(),
        "the DHT was asked about a peer pkarr had answered for"
    );

    let unknown = dht_lookup::DhtLookup::new(
        SecretKey::from_bytes(&[0x60; 32]),
        test_dht_node(&testnet),
        PkarrFound::default(),
    );
    let mut answers = unknown.resolve(listener.id()).unwrap();
    let answer = n0_future::StreamExt::next(&mut answers).await.unwrap();
    assert!(
        answer.is_ok(),
        "a peer no pkarr relay answered for is still found on the DHT"
    );

    listener.close().await;
    relay_server.shutdown().await.expect("stop the test relay");
}

/// R7-1: privacy mode sends nothing to the DHT. A relay-only endpoint handed a node puts no
/// record there, where a public one on the same network has put its own meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_only_endpoint_puts_nothing_on_the_dht() {
    let testnet = mainline::Testnet::builder(8)
        .bind_address(Ipv4Addr::LOCALHOST)
        .build()
        .unwrap();
    let (_map, relay, relay_server) = run_relay_server().await.expect("start a local test relay");
    let down = closed_pkarr_relay();
    let private = config(EndpointMode::RelayOnly, 0x6a, &relay, &down)
        .dht(test_dht_node(&testnet))
        .bind()
        .await
        .unwrap();
    let public = config(EndpointMode::Public, 0x6b, &relay, &down)
        .dht(test_dht_node(&testnet))
        .bind()
        .await
        .unwrap();
    for endpoint in [&private, &public] {
        tokio::time::timeout(TEST_TIMEOUT, endpoint.online())
            .await
            .expect("each endpoint reaches its home relay in time");
    }
    let reader = test_dht_node(&testnet);
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    while reader.get(&public.id()).await.ok().flatten().is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the public endpoint's record reaches the DHT in time"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(
        reader.get(&private.id()).await,
        Ok(None),
        "the relay-only endpoint put no record"
    );
    private.close().await;
    public.close().await;
    relay_server.shutdown().await.expect("stop the test relay");
}

/// Wave R3, the infra-off gate's stall: iroh 1.3 forwards relay datagrams one at a time,
/// so datagrams for a relay that never connects (ours, once dead) hold up every relay send
/// behind them. While the last resort stands in, a relay it marked dead
/// (`crate::relays::unreachable`) leaves every dialed address: a stream of dials naming it,
/// as a mailbox route that names our relay keeps making, never holds up a dial over the
/// relay that works. The dialer is public: in privacy mode a relay it never chose leaves
/// the address anyway (`crate::relays::trusted`), which would hide what this checks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dials_naming_a_dead_relay_do_not_stall_the_live_one() {
    let (_map, live, live_server) = run_relay_server().await.expect("start a local test relay");
    let dead: RelayUrl = format!(
        "https://localhost:{}/",
        closed_pkarr_relay().port().unwrap()
    )
    .parse()
    .unwrap();
    let down = closed_pkarr_relay();
    let dialer = config(EndpointMode::Public, 0x5e, &live, &down)
        .bind()
        .await
        .unwrap();
    let listener = config(EndpointMode::RelayOnly, 0x5f, &live, &down)
        .bind()
        .await
        .unwrap();
    for endpoint in [&dialer, &listener] {
        tokio::time::timeout(TEST_TIMEOUT, endpoint.online())
            .await
            .expect("each endpoint reaches the live relay in time");
    }
    crate::relays::unreachable::set_unreachable(
        dialer.id(),
        crate::relays::unreachable::DeadBy::LastResort,
        [dead.clone()],
    );

    // An endpoint nobody runs, dialed again and again by a route naming the dead relay.
    let ghost = SecretKey::from_bytes(&[0x7f; 32]).public();
    let spammer = dialer.clone();
    let route = EndpointAddr::new(ghost).with_relay_url(dead.clone());
    let spam = tokio::spawn(async move {
        let mut dials = tokio::task::JoinSet::new();
        loop {
            let (endpoint, route) = (spammer.clone(), route.clone());
            dials.spawn(async move {
                let dial = crate::peer_protocol::connect_alpn(&endpoint, route, LOOKUP_TEST_ALPN);
                let _ = tokio::time::timeout(Duration::from_secs(10), dial).await;
            });
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    tokio::time::sleep(Duration::from_secs(5)).await;

    listener.set_alpns(vec![LOOKUP_TEST_ALPN.to_vec()]);
    let server = listener.clone();
    let accepted = tokio::spawn(async move { server.accept().await?.await.ok() });
    let route = EndpointAddr::new(listener.id())
        .with_relay_url(dead)
        .with_relay_url(live.clone());
    let connection = tokio::time::timeout(
        Duration::from_secs(10),
        crate::peer_protocol::connect_alpn(&dialer, route, LOOKUP_TEST_ALPN),
    )
    .await
    .expect("the dial over the live relay is not held up")
    .expect("the dialer reaches the listener");
    assert_eq!(connection.remote_id(), listener.id());
    connection.close(VarInt::from_u32(0), b"done");
    spam.abort();
    accepted.abort();
    crate::relays::unreachable::forget_endpoint(dialer.id());
    dialer.close().await;
    listener.close().await;
    live_server.shutdown().await.expect("stop the test relay");
}

/// How long a dial that cannot reach its peer is given before it counts as unreachable.
const UNREACHABLE_WAIT: Duration = Duration::from_secs(3);

/// Whether `dialer` reaches the peer at `route` on [`LOOKUP_TEST_ALPN`] within `wait`.
async fn reaches(dialer: &Endpoint, route: &EndpointAddr, wait: Duration) -> bool {
    let dial = crate::peer_protocol::connect_alpn(dialer, route.clone(), LOOKUP_TEST_ALPN);
    match tokio::time::timeout(wait, dial).await {
        Ok(Ok(connection)) => {
            connection.close(VarInt::from_u32(0), b"done");
            true
        }
        _ => false,
    }
}

/// `listener` takes [`LOOKUP_TEST_ALPN`] and completes every connection it gets, holding
/// each until the task is aborted.
fn accept_all(listener: &Endpoint) -> JoinHandle<()> {
    listener.set_alpns(vec![LOOKUP_TEST_ALPN.to_vec()]);
    let server = listener.clone();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Some(incoming) = server.accept().await {
            if let Ok(connection) = incoming.await {
                held.push(connection);
            }
        }
    })
}

/// R7-4: in privacy mode a relay a peer names for itself is one that peer chose, so a
/// dial naming it (a device route) and a lookup finding it (the peer's record on our
/// pkarr relay) both leave it out: the device never connects there, and the peer, on
/// that relay alone, is unreachable from here. A public endpoint still reaches the peer
/// there, so the relay's count of clients would show the privacy one had it connected.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_privacy_dial_never_reaches_a_relay_the_peer_chose() {
    let (_map, theirs, their_server) = run_relay_server().await.expect("start a local test relay");
    let (_map, ours, our_server) = run_relay_server().await.expect("start a local test relay");
    let pkarr = LocalPkarrRelay::start().await.unwrap();
    let listener = config(EndpointMode::RelayOnly, 0xc0, &theirs, pkarr.url())
        .bind()
        .await
        .unwrap();
    record_naming(&pkarr, listener.id(), &theirs).await;
    let accepting = accept_all(&listener);
    // How many distinct endpoints have connected to the peer's relay.
    let clients_seen = || their_server.metrics().server.unique_client_keys.get();
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    while clients_seen() == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the listener connects in time"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let before = clients_seen();

    let private = config(EndpointMode::RelayOnly, 0xc1, &ours, pkarr.url())
        .bind()
        .await
        .unwrap();
    tokio::time::timeout(TEST_TIMEOUT, private.online())
        .await
        .expect("the privacy endpoint reaches its own relay in time");
    let route = EndpointAddr::new(listener.id()).with_relay_url(theirs.clone());
    assert!(crate::relays::names_only_untrusted_relays(
        private.id(),
        &route
    ));
    assert!(!reaches(&private, &route, UNREACHABLE_WAIT).await);
    assert!(
        !reaches(
            &private,
            &EndpointAddr::new(listener.id()),
            UNREACHABLE_WAIT
        )
        .await
    );
    assert_eq!(
        clients_seen(),
        before,
        "the privacy endpoint never connected to the peer's relay"
    );

    let public = config(EndpointMode::Public, 0xc2, &ours, pkarr.url())
        .bind()
        .await
        .unwrap();
    assert!(!crate::relays::names_only_untrusted_relays(
        public.id(),
        &route
    ));
    assert!(reaches(&public, &route, TEST_TIMEOUT).await);
    assert_eq!(clients_seen(), before + 1);
    accepting.abort();
    for endpoint in [private, public, listener] {
        endpoint.close().await;
    }
    their_server.shutdown().await.expect("stop the test relay");
    our_server.shutdown().await.expect("stop the test relay");
}

/// R7-4: pairing in privacy mode, the approver's side. The joiner homes on a custom relay
/// its code names; the user entered that code on this device, so the approver trusts the
/// relay for that attempt, toward the joiner alone: the dial reaches the joiner there, and
/// another peer on that relay is not dialed over it. Once the attempt ends the relay is
/// untrusted again, and a later attempt that does not get through leaves it so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pairing_attempt_trusts_the_codes_relay_until_it_ends() {
    let (_map, custom, custom_server) = run_relay_server().await.expect("start a local test relay");
    let (_map, ours, our_server) = run_relay_server().await.expect("start a local test relay");
    let down = closed_pkarr_relay();
    let on_custom = |key: u8| config(EndpointMode::RelayOnly, key, &custom, &down);
    let joiner = on_custom(0xc7).bind().await.unwrap();
    // Another peer homed on the same relay, which the code does not name.
    let stranger = on_custom(0xc9).bind().await.unwrap();
    for endpoint in [&joiner, &stranger] {
        tokio::time::timeout(TEST_TIMEOUT, endpoint.online())
            .await
            .expect("each peer reaches the custom relay in time");
    }
    let accepting = accept_all(&joiner);
    let stranger_accepting = accept_all(&stranger);
    let approver = config(EndpointMode::RelayOnly, 0xc8, &ours, &down)
        .bind()
        .await
        .unwrap();
    tokio::time::timeout(TEST_TIMEOUT, approver.online())
        .await
        .expect("the approver reaches its own relay in time");
    let untrusted =
        |addr: &EndpointAddr| crate::relays::names_only_untrusted_relays(approver.id(), addr);
    let code = EndpointAddr::new(joiner.id()).with_relay_url(custom.clone());
    let other = EndpointAddr::new(stranger.id()).with_relay_url(custom.clone());
    assert!(untrusted(&code));

    let attempt =
        crate::relays::trust_relays_for_attempt(approver.id(), joiner.id(), [custom.clone()]);
    assert!(!untrusted(&code));
    assert!(
        reaches(&approver, &code, TEST_TIMEOUT).await,
        "the pairing dial gets through"
    );
    assert!(untrusted(&other));
    assert!(
        !reaches(&approver, &other, UNREACHABLE_WAIT).await,
        "another peer naming the code's relay is not dialed over it"
    );
    drop(attempt);
    assert!(untrusted(&code));

    // A later attempt whose joiner is gone ends without success: the relay is untrusted again.
    accepting.abort();
    stranger_accepting.abort();
    joiner.close().await;
    stranger.close().await;
    let attempt =
        crate::relays::trust_relays_for_attempt(approver.id(), joiner.id(), [custom.clone()]);
    assert!(!reaches(&approver, &code, UNREACHABLE_WAIT).await);
    drop(attempt);
    assert!(untrusted(&code));
    assert!(!crate::relays::trusted::is_trusted(approver.id(), &custom));
    approver.close().await;
    custom_server.shutdown().await.expect("stop the test relay");
    our_server.shutdown().await.expect("stop the test relay");
}

/// R7-4: a relay the user chose stays usable in privacy mode. A trusted Space's pin
/// reaches a peer homed there, whether the choice named it at the bind or the app's
/// relay plan trusts it later; the same dial fails while the pin is not trusted. One of
/// the user's own relays does too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_privacy_dial_takes_the_users_own_relays_and_trusted_space_pins() {
    let (_map, space, space_server) = run_relay_server().await.expect("start a local test relay");
    let (_map, ours, our_server) = run_relay_server().await.expect("start a local test relay");
    let down = closed_pkarr_relay();
    let listener = config(EndpointMode::RelayOnly, 0xc3, &space, &down)
        .bind()
        .await
        .unwrap();
    tokio::time::timeout(TEST_TIMEOUT, listener.online())
        .await
        .expect("the listener reaches the Space relay in time");
    let accepting = accept_all(&listener);
    let route = EndpointAddr::new(listener.id()).with_relay_url(space.clone());
    let stored = RelayChoice::Custom(CustomRelays::parse(&[ours.as_str()]).unwrap());
    let trusted = stored.with_space_relays([space.clone()]);
    let on = |key: u8, choice: &RelayChoice| {
        EndpointConfig::new(SecretKey::from_bytes(&[key; 32]), EndpointMode::RelayOnly)
            .relays(choice.clone())
            .insecure_test_relays()
            .test_pkarr_relays(vec![down.clone()])
    };

    let later = on(0xc4, &stored).bind().await.unwrap();
    tokio::time::timeout(TEST_TIMEOUT, later.online())
        .await
        .expect("the dialer reaches its own relay in time");
    assert!(
        !reaches(&later, &route, UNREACHABLE_WAIT).await,
        "an untrusted pin is not used"
    );
    crate::relays::trust_relay_choice(later.id(), &trusted);
    assert!(
        reaches(&later, &route, TEST_TIMEOUT).await,
        "a pin trusted later is used"
    );

    let at_bind = on(0xc5, &trusted).bind().await.unwrap();
    assert!(
        reaches(&at_bind, &route, TEST_TIMEOUT).await,
        "a pin trusted at the bind is used"
    );

    let own = RelayChoice::Custom(CustomRelays::parse(&[ours.as_str(), space.as_str()]).unwrap());
    let own = on(0xc6, &own).bind().await.unwrap();
    assert!(
        reaches(&own, &route, TEST_TIMEOUT).await,
        "the user's own relay is used"
    );
    accepting.abort();
    for endpoint in [later, at_bind, own, listener] {
        endpoint.close().await;
    }
    space_server.shutdown().await.expect("stop the test relay");
    our_server.shutdown().await.expect("stop the test relay");
}
