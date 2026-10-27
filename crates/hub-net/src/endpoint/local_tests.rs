//! Task-scoped test isolation preserves transport mode without public discovery or relay traffic.
//! No shipped build enables this helper; ordinary endpoint defaults are unchanged.

use super::{EndpointConfig, RelayChoice, RelayMode};
use std::{future::Future, net::IpAddr};

tokio::task_local! {
    static NETWORK: LocalNetwork;
}

#[derive(Clone)]
pub(super) struct LocalNetwork {
    relays: Option<RelayChoice>,
}
impl LocalNetwork {
    pub(super) fn relay_mode(&self, configured: &RelayChoice) -> Option<RelayMode> {
        let choice = self.relays.as_ref().unwrap_or(configured);
        let local = choice
            .preferred_urls()
            .into_iter()
            .filter(|url| {
                url.host_str().is_some_and(|host| {
                    host == "localhost"
                        || host
                            .trim_start_matches('[')
                            .trim_end_matches(']')
                            .parse::<IpAddr>()
                            .is_ok_and(|ip| ip.is_loopback())
                })
            })
            .collect::<Vec<_>>();
        if local.is_empty() {
            None
        } else {
            Some(RelayMode::Custom(local.into_iter().collect()))
        }
    }
}

pub(super) fn current() -> Option<LocalNetwork> {
    NETWORK.try_with(Clone::clone).ok()
}

impl EndpointConfig {
    /// Runs test endpoint binds without public relay, pkarr, DHT or portmapper traffic.
    /// Public and RelayOnly modes retain their actual IP-bind/filter behavior. An
    /// override replaces the chosen relays; only loopback URLs can enter its map.
    /// With no override, any explicitly chosen loopback relays remain available.
    /// Tokio task locals are not inherited by spawned tasks: scope each binding future.
    pub async fn with_local_test_network<F: Future>(
        relays_override: Option<RelayChoice>,
        future: F,
    ) -> F::Output {
        NETWORK
            .scope(
                LocalNetwork {
                    relays: relays_override,
                },
                future,
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EndpointMode, relays::CustomRelays};

    #[tokio::test]
    async fn scope_is_task_local_and_preserves_only_explicit_loopback_relays() {
        assert!(current().is_none());
        EndpointConfig::with_local_test_network(None, async {
            let network = current().unwrap();
            assert!(network.relay_mode(&RelayChoice::Default).is_none());
            let choice = RelayChoice::Custom(
                CustomRelays::parse(&["http://127.0.0.1:9/", "https://example.invalid/"]).unwrap(),
            );
            let Some(RelayMode::Custom(map)) = network.relay_mode(&choice) else {
                panic!("the loopback relay remains selected");
            };
            assert_eq!(map.urls::<Vec<_>>().len(), 1);
            assert!(tokio::spawn(async { current().is_none() }).await.unwrap());
        })
        .await;
        assert!(current().is_none());
    }

    #[tokio::test]
    async fn isolated_public_bind_retains_requested_ip_port() {
        let probe = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = std::num::NonZeroU16::new(probe.local_addr().unwrap().port()).unwrap();
        drop(probe);
        EndpointConfig::with_local_test_network(None, async {
            let endpoint = EndpointConfig::new(
                iroh::SecretKey::from_bytes(&[173; 32]),
                EndpointMode::Public,
            )
            .bind_port(port)
            .bind()
            .await
            .unwrap();
            assert!(
                endpoint
                    .bound_sockets()
                    .iter()
                    .any(|address| address.port() == port.get())
            );
            endpoint.close().await;
        })
        .await;
    }
}
