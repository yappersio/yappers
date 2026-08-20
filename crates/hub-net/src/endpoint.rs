use std::{
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    num::NonZeroU16,
    time::Duration,
};

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    ids::IrohEndpointId as CoreEndpointId,
    limits::{DIRECT_ADDRESS_STRING_BYTES, RELAY_URL_BYTES},
    manifest::{DeviceRouteEnvelope, DirectRouteAddress},
};

use iroh::{
    Endpoint, SecretKey,
    address_lookup::AddrFilter,
    endpoint::{BindError, QuicTransportConfig, VarInt, presets},
};

const TRANSPORT_MAX_BIDI_STREAMS: u32 = 8;
const TRANSPORT_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const TRANSPORT_DATAGRAM_RECEIVE_BUFFER_BYTES: usize = 64 * 1024;
const TRANSPORT_DATAGRAM_SEND_BUFFER_BYTES: usize = 16 * 1024;

/// Discovery and relay policy applied when binding a Hub endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointMode {
    /// N0 DNS discovery and public relay assistance for normal clients.
    Public,
    /// N0 public relays only, for transport measurement and diagnostics.
    RelayOnly,
    /// Loopback-only direct transport with no discovery or relay services.
    LocalOnly,
}

/// Inputs required to bind one stable device transport identity.
pub struct EndpointConfig {
    secret_key: SecretKey,
    mode: EndpointMode,
    local_port: Option<NonZeroU16>,
}

impl std::fmt::Debug for EndpointConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EndpointConfig")
            .field("endpoint_id", &self.secret_key.public())
            .field("mode", &self.mode)
            .field("local_port", &self.local_port)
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
        }
    }

    /// Requests a stable loopback UDP port when binding in [`EndpointMode::LocalOnly`].
    #[must_use]
    pub const fn local_port(mut self, port: NonZeroU16) -> Self {
        self.local_port = Some(port);
        self
    }

    #[must_use]
    pub fn endpoint_id(&self) -> iroh::EndpointId {
        self.secret_key.public()
    }

    /// Binds without silently replacing the caller-owned stable endpoint key.
    pub async fn bind(self) -> Result<Endpoint, BindError> {
        match self.mode {
            EndpointMode::Public => {
                Endpoint::builder(presets::N0)
                    .secret_key(self.secret_key)
                    .transport_config(hub_transport_config())
                    .bind()
                    .await
            }
            EndpointMode::RelayOnly => {
                Endpoint::builder(presets::N0)
                    .secret_key(self.secret_key)
                    .transport_config(hub_transport_config())
                    .addr_filter(AddrFilter::relay_only())
                    .clear_ip_transports()
                    .bind()
                    .await
            }
            EndpointMode::LocalOnly => {
                let builder = Endpoint::builder(presets::Minimal)
                    .secret_key(self.secret_key)
                    .transport_config(hub_transport_config())
                    .clear_ip_transports()
                    .bind_addr((
                        Ipv4Addr::LOCALHOST,
                        self.local_port.map_or(0, NonZeroU16::get),
                    ))
                    .expect("the static loopback bind address is valid");
                builder.bind().await
            }
        }
    }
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

fn hub_transport_config() -> QuicTransportConfig {
    QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(VarInt::from_u32(TRANSPORT_MAX_BIDI_STREAMS))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .datagram_receive_buffer_size(Some(TRANSPORT_DATAGRAM_RECEIVE_BUFFER_BYTES))
        .datagram_send_buffer_size(TRANSPORT_DATAGRAM_SEND_BUFFER_BYTES)
        .max_idle_timeout(Some(
            TRANSPORT_IDLE_TIMEOUT
                .try_into()
                .expect("the static Hub idle timeout fits QUIC VarInt milliseconds"),
        ))
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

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

        let rebound = EndpointConfig::new(secret, EndpointMode::LocalOnly)
            .local_port(NonZeroU16::new(port).unwrap())
            .bind()
            .await
            .unwrap();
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
}
