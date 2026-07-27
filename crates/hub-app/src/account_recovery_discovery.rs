use std::{
    collections::BTreeMap,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::Arc,
    time::{Duration, Instant},
};

use hub_crypto::OsEntropy;
use hub_net::{IrohEndpoint, IrohEndpointAddr, IrohEndpointId};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::{
    HubApp,
    account_recovery::{AccountRecoveryContext, recover_from_endpoint},
};

const DISCOVERY_MAGIC: &[u8; 8] = b"HUBREC1\0";
const DISCOVERY_BYTES: usize = 8 + 32 + 32 + 1 + 16 + 2;
const DISCOVERY_PORT_START: u16 = 49_152;
const DISCOVERY_PORT_COUNT: u16 = 32;
const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(5);
const RETRY_COOLDOWN: Duration = Duration::from_secs(20);
const MAX_RECENT_PEERS: usize = 32;

pub(crate) struct AccountRecoveryDiscoveryRuntime {
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

impl AccountRecoveryDiscoveryRuntime {
    pub(crate) fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        context: AccountRecoveryContext,
    ) -> Result<Self, io::Error> {
        let socket = bind_socket()?;
        let cancel = CancellationToken::new();
        let task = tokio::spawn(run(
            app,
            endpoint,
            context,
            Arc::new(socket),
            cancel.clone(),
        ));
        Ok(Self { cancel, task })
    }

    pub(crate) async fn shutdown(self) -> Result<(), tokio::task::JoinError> {
        self.cancel.cancel();
        self.task.await
    }
}

fn bind_socket() -> Result<tokio::net::UdpSocket, io::Error> {
    let mut last_error = None;
    for offset in 0..DISCOVERY_PORT_COUNT {
        let address = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT_START + offset);
        match UdpSocket::bind(address) {
            Ok(socket) => {
                socket.set_nonblocking(true)?;
                socket.set_broadcast(true)?;
                return tokio::net::UdpSocket::from_std(socket);
            }
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => last_error = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(last_error.unwrap_or_else(|| io::Error::new(io::ErrorKind::AddrInUse, "no recovery port")))
}

async fn run(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    context: AccountRecoveryContext,
    socket: Arc<tokio::net::UdpSocket>,
    cancel: CancellationToken,
) {
    let advertisement = advertisement(&context, &endpoint);
    let mut interval = tokio::time::interval(ANNOUNCE_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut buffer = [0_u8; DISCOVERY_BYTES];
    let mut attempted = BTreeMap::<[u8; 32], Instant>::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = interval.tick() => {
                announce(&socket, &advertisement).await;
                attempted.retain(|_, instant| instant.elapsed() < RETRY_COOLDOWN);
            }
            received = socket.recv_from(&mut buffer) => {
                let Ok((length, _)) = received else {
                    continue;
                };
                if length != DISCOVERY_BYTES
                    || &buffer[..DISCOVERY_MAGIC.len()] != DISCOVERY_MAGIC
                    || &buffer[8..40] != context.material().topic_id().as_bytes()
                {
                    continue;
                }
                let mut endpoint_bytes = [0_u8; 32];
                endpoint_bytes.copy_from_slice(&buffer[40..72]);
                if endpoint_bytes == *endpoint.id().as_bytes()
                    || attempted.contains_key(&endpoint_bytes)
                    || attempted.len() >= MAX_RECENT_PEERS
                {
                    continue;
                }
                let Ok(peer) = IrohEndpointId::from_bytes(&endpoint_bytes) else {
                    continue;
                };
                let Some(peer_socket) = decode_socket_address(&buffer[72..]) else {
                    continue;
                };
                attempted.insert(endpoint_bytes, Instant::now());
                let app = Arc::clone(&app);
                let endpoint = endpoint.clone();
                let context = context.clone();
                tokio::spawn(async move {
                    let mut entropy = OsEntropy;
                    let _ = recover_from_endpoint(
                        &app,
                        &endpoint,
                        &context,
                        IrohEndpointAddr::new(peer).with_ip_addr(peer_socket),
                        &mut entropy,
                    )
                    .await;
                });
            }
        }
    }
}

fn advertisement(
    context: &AccountRecoveryContext,
    endpoint: &IrohEndpoint,
) -> [u8; DISCOVERY_BYTES] {
    let mut bytes = [0_u8; DISCOVERY_BYTES];
    bytes[..8].copy_from_slice(DISCOVERY_MAGIC);
    bytes[8..40].copy_from_slice(context.material().topic_id().as_bytes());
    bytes[40..72].copy_from_slice(endpoint.id().as_bytes());
    if let Some(address) = preferred_address(&endpoint.addr()) {
        encode_socket_address(address, &mut bytes[72..]);
    }
    bytes
}

fn preferred_address(address: &IrohEndpointAddr) -> Option<SocketAddr> {
    let mut addresses = address.ip_addrs().collect::<Vec<_>>();
    addresses.sort_by_key(|address| {
        (
            address.ip().is_loopback(),
            !address.is_ipv4(),
            address.port(),
        )
    });
    addresses.into_iter().next().copied()
}

fn encode_socket_address(address: SocketAddr, destination: &mut [u8]) {
    match address.ip() {
        IpAddr::V4(ip) => {
            destination[0] = 4;
            destination[1..5].copy_from_slice(&ip.octets());
        }
        IpAddr::V6(ip) => {
            destination[0] = 6;
            destination[1..17].copy_from_slice(&ip.octets());
        }
    }
    destination[17..19].copy_from_slice(&address.port().to_be_bytes());
}

fn decode_socket_address(encoded: &[u8]) -> Option<SocketAddr> {
    let port = u16::from_be_bytes([*encoded.get(17)?, *encoded.get(18)?]);
    if port == 0 {
        return None;
    }
    match *encoded.first()? {
        4 => Some(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(
                *encoded.get(1)?,
                *encoded.get(2)?,
                *encoded.get(3)?,
                *encoded.get(4)?,
            )),
            port,
        )),
        6 => {
            let octets: [u8; 16] = encoded.get(1..17)?.try_into().ok()?;
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port))
        }
        _ => None,
    }
}

async fn announce(socket: &tokio::net::UdpSocket, advertisement: &[u8; DISCOVERY_BYTES]) {
    for offset in 0..DISCOVERY_PORT_COUNT {
        let port = DISCOVERY_PORT_START + offset;
        let _ = socket
            .send_to(advertisement, SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
            .await;
        let _ = socket
            .send_to(advertisement, SocketAddrV4::new(Ipv4Addr::BROADCAST, port))
            .await;
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::{sync::Arc, time::Duration};

    use hub_crypto::AccountMnemonic;
    use hub_net::EndpointMode;

    use super::*;
    use crate::{
        AccountProtocolServer, InitialVaultProtector, account_recovery::AccountRecoveryContext,
        pairing_authorization::load_current_governance,
    };

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[tokio::test]
    async fn lan_discovery_joins_independent_seed_devices() {
        let first_directory = tempfile::tempdir().unwrap();
        let second_directory = tempfile::tempdir().unwrap();
        let first = Arc::new(HubApp::open(Some(first_directory.path())).unwrap());
        let second = Arc::new(HubApp::open(Some(second_directory.path())).unwrap());
        first
            .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        second
            .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let material = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_recovery_material()
            .unwrap();
        let first_context = AccountRecoveryContext::load(&first, material).unwrap();
        let second_context = AccountRecoveryContext::load(&second, material).unwrap();
        let first_server = AccountProtocolServer::start(Arc::clone(&first), EndpointMode::Public)
            .await
            .unwrap();
        let second_server = AccountProtocolServer::start(Arc::clone(&second), EndpointMode::Public)
            .await
            .unwrap();
        let first_discovery = AccountRecoveryDiscoveryRuntime::spawn(
            Arc::clone(&first),
            first_server.endpoint().clone(),
            first_context.clone(),
        )
        .unwrap();
        let second_discovery = AccountRecoveryDiscoveryRuntime::spawn(
            Arc::clone(&second),
            second_server.endpoint().clone(),
            second_context,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let governance =
                    load_current_governance(first.store(), first_context.account_id()).unwrap();
                if governance
                    .complete()
                    .authority_snapshot()
                    .unwrap()
                    .manifest()
                    .id_body
                    .active_devices
                    .len()
                    == 2
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap();

        first_discovery.shutdown().await.unwrap();
        second_discovery.shutdown().await.unwrap();
        first_server.shutdown().await.unwrap();
        second_server.shutdown().await.unwrap();
    }
}
