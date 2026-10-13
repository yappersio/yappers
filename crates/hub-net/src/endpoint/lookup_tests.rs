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

/// A peer on other relays than the dialer's: the dialer's own relay, its
/// first guess, does not lead there, and only the peer's record on our
/// pkarr relay does.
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
    let dialer = config(EndpointMode::RelayOnly, 0x53, &ours, pkarr.url())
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
