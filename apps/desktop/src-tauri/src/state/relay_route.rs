//! Read-only relay-route evidence for the swarm's `relay_route` probe: the
//! account endpoint's connected home relays, and the selected route of its
//! live connections to one peer account (direct, relay, or both, with the
//! relay URLs). No network operation, lock or relay connection is opened.

use hub_net::{endpoint_connection_route_to, endpoint_home_relays};
use serde_json::{Value, json};

use super::{DesktopState, DesktopStateError, encode_id};

impl DesktopState {
    /// The account endpoint's home relays, and the selected path of its live
    /// connections to `peer_account_id` when one is observed.
    pub async fn relay_route(
        &self,
        peer_account_id: Option<String>,
    ) -> Result<Value, DesktopStateError> {
        let peer_endpoint = match peer_account_id.as_deref() {
            Some(account) => {
                let account = encode_id(super::parse_account_id(account)?.as_bytes());
                self.connected_peers().await?.endpoint_of_account(&account)
            }
            None => None,
        };
        let network = self.network.lock().await;
        let endpoint = network
            .mailbox_endpoint()
            .ok_or(DesktopStateError::FriendNetworkUnavailable)?;
        let home_relays: Vec<Value> = endpoint_home_relays(&endpoint)
            .into_iter()
            .map(|status| {
                json!({
                    "url": status.url.to_string(),
                    "connected": status.connected,
                    "lastError": status.last_error,
                })
            })
            .collect();
        let route = peer_endpoint
            .and_then(|peer| endpoint_connection_route_to(endpoint.id(), peer))
            .map(|route| {
                json!({
                    "peerEndpointId": peer_endpoint
                        .map(|peer| encode_id(peer.as_bytes()))
                        .unwrap_or_default(),
                    "direct": route.direct,
                    "relay": route.relay,
                    "directCandidate": route.any_direct,
                    "relayUrls": route
                        .relay_urls
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>(),
                    "rttMs": route.rtt_ms,
                    "connectionCount": route.connection_count,
                })
            });
        Ok(json!({
            "endpointId": encode_id(endpoint.id().as_bytes()),
            "homeRelays": home_relays,
            "peerAccountId": peer_account_id,
            "route": route,
        }))
    }
}
