//! Privacy mode's direct paths on the local network (`private_lan`): two privacy-mode
//! endpoints on one LAN connect directly, every address a privacy-mode endpoint shares is
//! private or link-local, and it asks no gateway for a port mapping. A relay on loopback
//! stands in for the user's; a loopback "LAN" stands in for the private network.

use iroh::{EndpointAddr, RelayUrl, test_utils::run_relay_server};

use super::*;
use crate::relays::CustomRelays;

const LAN_TEST_ALPN: &[u8] = b"hub-test/private-lan";
const TEST_TIMEOUT: Duration = Duration::from_secs(30);

/// A privacy-mode endpoint keyed by `key` on the local test relay `relay`, reaching no
/// pkarr relay.
fn privacy(key: u8, relay: &RelayUrl) -> EndpointConfig {
    EndpointConfig::new(SecretKey::from_bytes(&[key; 32]), EndpointMode::RelayOnly)
        .relays(RelayChoice::Custom(
            CustomRelays::parse(&[relay.as_str()]).unwrap(),
        ))
        .insecure_test_relays()
        .test_pkarr_relays(Vec::new())
}

/// The loopback network two test endpoints share as their "LAN".
fn loopback_lan() -> Vec<LanBinding> {
    vec![LanBinding {
        address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        prefix_len: 8,
        scope_id: 0,
    }]
}

#[test]
fn privacy_mode_asks_no_gateway_for_a_port_mapping() {
    assert!(matches!(
        portmapper_for(EndpointMode::RelayOnly),
        PortmapperConfig::Disabled
    ));
    assert!(matches!(
        portmapper_for(EndpointMode::LocalOnly),
        PortmapperConfig::Disabled
    ));
    assert!(!matches!(
        portmapper_for(EndpointMode::Public),
        PortmapperConfig::Disabled
    ));
}

/// Two privacy-mode endpoints on one network, dialing by relay alone, move their connection
/// onto a direct path.
#[tokio::test]
async fn two_privacy_endpoints_on_one_lan_connect_directly() {
    let (_map, relay, relay_server) = run_relay_server().await.expect("start a local test relay");
    let listener = privacy(0xd1, &relay)
        .test_lan_bindings(loopback_lan())
        .bind()
        .await
        .unwrap();
    let dialer = privacy(0xd2, &relay)
        .test_lan_bindings(loopback_lan())
        .bind()
        .await
        .unwrap();
    tokio::time::timeout(TEST_TIMEOUT, listener.online())
        .await
        .expect("the listener reaches its home relay in time");
    listener.set_alpns(vec![LAN_TEST_ALPN.to_vec()]);
    let server = listener.clone();
    let accepted = tokio::spawn(async move {
        server
            .accept()
            .await
            .expect("the listener accepts")
            .await
            .expect("the incoming connection completes")
    });
    let connection = tokio::time::timeout(
        TEST_TIMEOUT,
        dialer.connect(
            EndpointAddr::new(listener.id()).with_relay_url(relay.clone()),
            LAN_TEST_ALPN,
        ),
    )
    .await
    .expect("the dial finishes in time")
    .expect("the dialer reaches the listener over the relay");
    let _accepted = accepted.await.unwrap();

    let direct = || {
        connection
            .paths()
            .iter()
            .any(|path| path.is_selected() && path.is_ip())
    };
    tokio::time::timeout(TEST_TIMEOUT, async {
        while !direct() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the connection moves onto the LAN path");

    connection.close(VarInt::from_u32(0), b"done");
    dialer.close().await;
    listener.close().await;
    relay_server.shutdown().await.expect("stop the test relay");
}

/// A privacy-mode endpoint on this machine's real interfaces binds and shares private and
/// link-local addresses alone: no public interface address, no reflexive address learned
/// from the relay, no mapped one.
#[tokio::test]
async fn a_privacy_endpoint_shares_private_addresses_alone() {
    let (_map, relay, relay_server) = run_relay_server().await.expect("start a local test relay");
    let endpoint = privacy(0xd3, &relay).bind().await.unwrap();
    tokio::time::timeout(TEST_TIMEOUT, endpoint.online())
        .await
        .expect("the endpoint reaches its home relay in time");
    // Long enough for iroh's first network report and direct address update.
    tokio::time::sleep(Duration::from_secs(3)).await;

    for socket in endpoint.bound_sockets() {
        assert!(
            is_private_lan_address(socket.ip()),
            "a privacy endpoint bound {socket}"
        );
    }
    for address in endpoint.addr().ip_addrs() {
        assert!(
            is_private_lan_address(address.ip()),
            "a privacy endpoint shares {address}"
        );
    }
    endpoint.close().await;
    relay_server.shutdown().await.expect("stop the test relay");
}

/// What a privacy-mode endpoint hands out of itself (`crate::shareable_addr`) names no IP
/// address, though it binds and reports LAN addresses; a public endpoint's names them.
#[tokio::test]
async fn a_privacy_endpoint_shares_its_relay_alone() {
    let (_map, relay, relay_server) = run_relay_server().await.expect("start a local test relay");
    let private = privacy(0xd4, &relay)
        .test_lan_bindings(loopback_lan())
        .bind()
        .await
        .unwrap();
    tokio::time::timeout(TEST_TIMEOUT, private.online())
        .await
        .expect("the endpoint reaches its home relay in time");
    let reports_lan = || private.addr().ip_addrs().next().is_some();
    tokio::time::timeout(TEST_TIMEOUT, async {
        while !reports_lan() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the endpoint reports its LAN address");
    let shared = crate::shareable_addr(&private);
    assert_eq!(shared.ip_addrs().count(), 0, "{shared:?}");
    assert_eq!(shared.relay_urls().collect::<Vec<_>>(), vec![&relay]);

    let public = EndpointConfig::new(SecretKey::from_bytes(&[0xd5; 32]), EndpointMode::Public)
        .relays(unserved_relay_choice())
        .test_pkarr_relays(Vec::new())
        .bind()
        .await
        .unwrap();
    // A public endpoint's shared address is all it reports (`address_policy`'s unit test).
    assert!(crate::relays::trusted::runs_in_privacy_mode(private.id()));
    assert!(!crate::relays::trusted::runs_in_privacy_mode(public.id()));

    private.close().await;
    public.close().await;
    relay_server.shutdown().await.expect("stop the test relay");
}

/// A relay choice nothing serves: a loopback port with nothing listening.
fn unserved_relay_choice() -> RelayChoice {
    let port = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    RelayChoice::Custom(
        CustomRelays::parse(&[format!("https://127.0.0.1:{port}").as_str()]).unwrap(),
    )
}
