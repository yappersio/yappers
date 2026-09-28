use std::{
    fmt,
    time::{Duration, Instant},
};

use hub_net::{
    BUNDLED_RELAY_URLS, CustomRelays, EndpointConfig, EndpointMode, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubRouterBuilder, HubTransportPath, RelayChoice,
};
use iroh::{SecretKey, protocol::AcceptError};
use tokio::time::timeout;

const MEASUREMENT_DATAGRAMS: u32 = 20;
const DATAGRAM_TIMEOUT: Duration = Duration::from_secs(2);

struct DatagramEcho;

impl fmt::Debug for DatagramEcho {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("DatagramEcho").finish()
    }
}

impl HubProtocolHandler for DatagramEcho {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        loop {
            let Ok(payload) = timeout(DATAGRAM_TIMEOUT, connection.read_datagram()).await else {
                return Ok(());
            };
            let payload = payload.map_err(AcceptError::from)?;
            connection
                .send_datagram(payload.to_vec())
                .map_err(AcceptError::from_err)?;
        }
    }
}

#[tokio::test]
#[ignore = "requires public Iroh relay"]
async fn relay_only_endpoints_measure_relay_transport_and_rtt() {
    measure_relay_only(RelayChoice::Default, [93; 32], [94; 32]).await;
}

/// The project's own relay (plan milestone M15) carries relay-only traffic on
/// its own: both endpoints name only it. `HUB_TEST_RELAY_URL` checks another
/// relay; the default is the first bundled one.
#[tokio::test]
#[ignore = "requires the project's public relay"]
async fn the_bundled_relay_carries_relay_only_traffic() {
    let url =
        std::env::var("HUB_TEST_RELAY_URL").unwrap_or_else(|_| BUNDLED_RELAY_URLS[0].to_owned());
    let relays = RelayChoice::Custom(CustomRelays::parse(&[url.as_str()]).unwrap());
    measure_relay_only(relays, [95; 32], [96; 32]).await;
}

async fn measure_relay_only(relays: RelayChoice, server_key: [u8; 32], client_key: [u8; 32]) {
    let server = EndpointConfig::new(SecretKey::from_bytes(&server_key), EndpointMode::RelayOnly)
        .relays(relays.clone())
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::FriendRequest, DatagramEcho)
        .unwrap()
        .spawn()
        .unwrap();
    router.endpoint().online().await;
    let client = EndpointConfig::new(SecretKey::from_bytes(&client_key), EndpointMode::RelayOnly)
        .relays(relays)
        .bind()
        .await
        .unwrap();
    client.online().await;
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();

    assert_eq!(
        connection.selected_transport().path,
        HubTransportPath::Relay
    );
    let selected_rtt = connection.selected_rtt().expect("relay RTT observation");
    let mut samples = Vec::with_capacity(MEASUREMENT_DATAGRAMS as usize);
    let mut lost = 0_u32;
    for sequence in 0..MEASUREMENT_DATAGRAMS {
        let payload = sequence.to_le_bytes();
        let started = Instant::now();
        connection.send_datagram(payload.to_vec()).unwrap();
        match timeout(DATAGRAM_TIMEOUT, connection.read_datagram()).await {
            Ok(Ok(received)) if received.as_ref() == payload => samples.push(started.elapsed()),
            Ok(Ok(_)) | Ok(Err(_)) | Err(_) => lost += 1,
        }
    }
    samples.sort_unstable();
    assert!(lost <= MEASUREMENT_DATAGRAMS / 4, "relay loss {lost}/20");
    assert!(!samples.is_empty());
    let p50 = percentile(&samples, 50);
    let p95 = percentile(&samples, 95);
    eprintln!(
        "relay path: selected_rtt_ms={}, datagrams={}, lost={}, rtt_p50_ms={}, rtt_p95_ms={}",
        selected_rtt.as_millis(),
        MEASUREMENT_DATAGRAMS,
        lost,
        p50.as_millis(),
        p95.as_millis()
    );

    connection.close(0_u8.into(), b"test complete");
    client.close().await;
    router.shutdown().await.unwrap();
}

fn percentile(samples: &[Duration], percentile: usize) -> Duration {
    let index = samples
        .len()
        .saturating_mul(percentile)
        .div_ceil(100)
        .saturating_sub(1);
    samples[index.min(samples.len() - 1)]
}
