//! Test-only: a privacy-mode endpoint that binds and reports a LAN address (loopback stands
//! in for the LAN) and reaches no relay, so the tests of every site that hands its address
//! out can check that none of it names an IP address (`hub_net::shareable_addr`).

use hub_net::{CustomRelays, EndpointConfig, EndpointMode, IrohEndpoint, LanBinding, RelayChoice};

/// A privacy-mode endpoint keyed by `key`, bound on loopback as its LAN, once it reports
/// that address.
pub(crate) async fn privacy_lan_endpoint(key: u8) -> IrohEndpoint {
    let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let endpoint = EndpointConfig::new(
        hub_net::IrohSecretKey::from_bytes(&[key; 32]),
        EndpointMode::RelayOnly,
    )
    .relays(RelayChoice::Custom(
        CustomRelays::parse(&[format!("https://127.0.0.1:{port}")]).unwrap(),
    ))
    .test_pkarr_relays(Vec::new())
    .test_lan_bindings(vec![LanBinding {
        address: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        prefix_len: 8,
        scope_id: 0,
    }])
    .bind()
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while endpoint.addr().ip_addrs().next().is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the privacy endpoint reports its LAN address");
    endpoint
}
